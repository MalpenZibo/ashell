use crate::{retry::RETRY_DELAY, stream::channel};
use futures::{FutureExt, SinkExt, Stream, StreamExt, select, stream::pending};
use inotify::{EventMask, Inotify, WatchMask};
use log::{debug, error, info, warn};
use pipewire::{context::ContextBox, core::PW_ID_CORE, main_loop::MainLoopRc};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, RwLock},
    thread,
    time::Duration,
};
use tokio::{
    sync::mpsc::{UnboundedReceiver, unbounded_channel},
    time::{Instant, sleep_until, timeout},
};

const DEV_DIR: &str = "/dev";
/// Webcam events closer together than this are one batch.
const WEBCAM_QUIET: Duration = Duration::from_millis(50);
const WEBCAM_BATCH_MAX: Duration = Duration::from_secs(1);
/// Recompute from /proc even without events so a lost batch cannot stick on (#1186).
const RECONCILE_INTERVAL: Duration = Duration::from_secs(2);

/// V4L2 caps (<linux/videodev2.h>).
const V4L2_CAP_VIDEO_CAPTURE: u32 = 0x0000_0001;
const V4L2_CAP_VIDEO_CAPTURE_MPLANE: u32 = 0x0000_1000;
const V4L2_CAP_VIDEO_M2M: u32 = 0x0000_0008;
const V4L2_CAP_VIDEO_M2M_MPLANE: u32 = 0x0000_4000;
const V4L2_CAP_META_CAPTURE: u32 = 0x0080_0000;

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Media {
    Video,
    Camera,
    Audio,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplicationNode {
    pub id: u32,
    pub media: Media,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrivacyData {
    nodes: Vec<ApplicationNode>,
    /// Open file descriptors on the video nodes that /proc shows.
    webcam_access: i32,
    /// Opens that /proc doesn't show (another user's process), known only
    /// from their events.
    webcam_hidden: i32,
}

impl PrivacyData {
    /// The streams `nodes` capturing, and `webcam_access` handles open on the
    /// webcams.
    pub fn new(nodes: Vec<ApplicationNode>, webcam_access: i32) -> Self {
        Self {
            nodes,
            webcam_access,
            webcam_hidden: 0,
        }
    }

    pub fn no_access(&self) -> bool {
        self.nodes.is_empty() && !self.webcam_access()
    }

    pub fn microphone_access(&self) -> bool {
        self.nodes.iter().any(|n| n.media == Media::Audio)
    }

    pub fn webcam_access(&self) -> bool {
        self.webcam_access + self.webcam_hidden > 0
            || self.nodes.iter().any(|n| n.media == Media::Camera)
    }

    pub fn screenshare_access(&self) -> bool {
        self.nodes.iter().any(|n| n.media == Media::Video)
    }

    /// Streams can't be followed without PipeWire. Returns whether any was dropped.
    fn forget_streams(&mut self) -> bool {
        let had_streams = !self.nodes.is_empty();
        self.nodes.clear();
        had_streams
    }

    fn update(&mut self, event: PrivacyEvent) {
        match event {
            PrivacyEvent::AddNode(node) => {
                self.nodes.push(node);
            }
            PrivacyEvent::RemoveNode(id) => {
                self.nodes.retain(|n| n.id != id);
            }
            PrivacyEvent::Webcam(batch) => {
                self.webcam_batch(batch);
                debug!(
                    "Webcam users: {} visible, {} hidden",
                    self.webcam_access, self.webcam_hidden
                );
            }
            // Handled in `updates()` (owns the set + recount).
            PrivacyEvent::CameraAdded { .. } | PrivacyEvent::CameraRemoved { .. } => {}
        }
    }

    /// Overwrite visible from a fresh /proc recount (self-heals #1186).
    fn reconcile_visible(&mut self, users: i32) -> bool {
        if self.webcam_access == users {
            false
        } else {
            debug!("Reconcile webcam users: {} -> {users}", self.webcam_access);
            self.webcam_access = users;
            true
        }
    }

    /// Clear a hidden count nothing corroborates (hidden is invisible to /proc).
    fn decay_hidden(&mut self) -> bool {
        if self.webcam_hidden == 0 {
            false
        } else {
            debug!("Decay stale hidden webcam users: {}", self.webcam_hidden);
            self.webcam_hidden = 0;
            true
        }
    }

    /// Count from /proc, not events. Hidden = expected − visible, but
    /// grows only on a lone open since merged events cannot be trusted.
    fn webcam_batch(&mut self, batch: WebcamBatch) {
        let expected = self.webcam_access + self.webcam_hidden + batch.opens - batch.closes;
        let lone_open = batch.opens == 1 && batch.closes == 0;
        self.webcam_hidden =
            (expected - batch.users).clamp(0, self.webcam_hidden + i32::from(lone_open));
        self.webcam_access = batch.users;
    }
}

#[derive(Debug, Clone)]
enum PrivacyEvent {
    AddNode(ApplicationNode),
    RemoveNode(u32),
    Webcam(WebcamBatch),
    CameraAdded { id: u32, path: PathBuf },
    CameraRemoved { id: u32 },
}

/// Parse a PipeWire hex caps string.
fn parse_device_caps(s: &str) -> Option<u32> {
    let hex = s
        .trim()
        .strip_prefix("0x")
        .or_else(|| s.trim().strip_prefix("0X"))?;
    u32::from_str_radix(hex, 16).ok()
}

/// Capture vs codec/metadata.
fn is_capture_caps(caps: u32) -> bool {
    let capture = caps & (V4L2_CAP_VIDEO_CAPTURE | V4L2_CAP_VIDEO_CAPTURE_MPLANE) != 0;
    let excluded =
        caps & (V4L2_CAP_VIDEO_M2M | V4L2_CAP_VIDEO_M2M_MPLANE | V4L2_CAP_META_CAPTURE) != 0;
    capture && !excluded
}

/// Camera device from `Video/Source` props; caps are primary, role is fallback.
fn camera_path(
    media_class: Option<&str>,
    device_api: Option<&str>,
    role: Option<&str>,
    device_caps: Option<&str>,
    capabilities: Option<&str>,
    api_path: Option<&str>,
    object_path: Option<&str>,
) -> Option<PathBuf> {
    if media_class != Some("Video/Source") {
        return None;
    }
    if device_api.is_some_and(|v| v != "v4l2") {
        return None;
    }
    let caps = device_caps
        .and_then(parse_device_caps)
        .or_else(|| capabilities.and_then(parse_device_caps));
    let caps_are_capture = caps.is_some_and(is_capture_caps);
    // Caps are primary: positive evidence of non-capture beats the role hint.
    // With no caps at all, fall back to the role hint.
    if caps.is_some() {
        if !caps_are_capture {
            return None;
        }
    } else if role != Some("Camera") {
        return None;
    }
    let path = api_path
        .map(PathBuf::from)
        .or_else(|| object_path.and_then(|p| p.strip_prefix("v4l2:").map(PathBuf::from)))?;
    if !is_webcam_device(&path) {
        return None;
    }
    Some(path)
}

/// Video consumer is a camera: role says so or target is a camera source.
fn video_consumer_is_camera(
    role: Option<&str>,
    target_object: Option<&str>,
    camera_ids: &HashSet<u32>,
) -> bool {
    if role == Some("Camera") {
        return true;
    }
    target_object
        .and_then(|s| s.parse::<u32>().ok())
        .is_some_and(|id| camera_ids.contains(&id))
}

/// Batched webcam events with the /proc count once they were over.
#[derive(Debug, Clone, Copy, Default)]
struct WebcamBatch {
    opens: i32,
    closes: i32,
    users: i32,
}

impl WebcamBatch {
    fn add(&mut self, open: bool) {
        if open {
            self.opens += 1;
        } else {
            self.closes += 1;
        }
    }
}

type WebcamEvents = Box<dyn Stream<Item = PrivacyEvent> + Unpin + Send>;

#[derive(Debug, Clone)]
pub struct Privacy {
    _private: (),
}

impl Privacy {
    pub async fn connect() -> anyhow::Result<Self> {
        Ok(Self { _private: () })
    }

    /// Current state first, then a snapshot per change. `None` set counts
    /// every `/dev/video*`; once known, only classified cameras count.
    pub fn updates(&self) -> impl Stream<Item = PrivacyData> + Send + 'static {
        channel(100, |mut output| async move {
            // None = unknown until PipeWire reports.
            let cameras: Arc<RwLock<Option<HashSet<PathBuf>>>> = Arc::new(RwLock::new(None));
            let mut webcam = webcam_listener(cameras.clone()).unwrap_or_else(|err| {
                warn!("Failed to connect to webcam: {err}");
                Box::new(pending::<PrivacyEvent>().boxed())
            });

            // Seed after listener; reconcile heals the startup race (#1186).
            let mut data = PrivacyData::new(Vec::new(), webcam_users(cameras.clone()).await);
            if output.send(data.clone()).await.is_err() {
                return;
            }

            let mut pipewire = None;
            let mut next_attempt = Instant::now();
            let mut connected_at = Instant::now();
            let mut unavailable = false;
            // PipeWire id -> device path.
            let mut camera_nodes: HashMap<u32, PathBuf> = HashMap::new();
            // Webcam batch since last reconcile.
            let mut saw_webcam = false;
            // Idle reconciles with visible == 0.
            let mut idle_ticks = 0u32;
            let mut reconcile = tokio::time::interval(RECONCILE_INTERVAL);
            // Skip immediate tick.
            reconcile.tick().await;

            loop {
                if pipewire.is_none() && Instant::now() >= next_attempt {
                    match create_pipewire_listener().await {
                        Ok(listener) => {
                            info!("Listening for privacy events");
                            unavailable = false;
                            connected_at = Instant::now();
                            pipewire = Some(listener);
                        }
                        Err(err) => {
                            if unavailable {
                                debug!("PipeWire is still not available: {err}");
                            } else {
                                warn!(
                                    "PipeWire is not available, retrying every {}s: {err}",
                                    RETRY_DELAY.as_secs()
                                );
                                unavailable = true;
                            }
                            next_attempt = Instant::now() + RETRY_DELAY;
                        }
                    }
                }

                let step = select! {
                    step = next_pipewire_step(&mut pipewire, next_attempt).fuse() => step,
                    value = webcam.next().fuse() => match value {
                        Some(event) => Step::Event(event),
                        None => Step::WebcamGone,
                    },
                    _ = reconcile.tick().fuse() => Step::Reconcile,
                };

                let changed = match step {
                    Step::Event(PrivacyEvent::CameraAdded { id, path }) => {
                        camera_nodes.insert(id, path.clone());
                        let set: HashSet<PathBuf> = camera_nodes.values().cloned().collect();
                        if let Ok(mut guard) = cameras.write() {
                            *guard = Some(set);
                        }
                        let users = webcam_users(cameras.clone()).await;
                        data.reconcile_visible(users)
                    }
                    Step::Event(PrivacyEvent::CameraRemoved { id }) => {
                        camera_nodes.remove(&id);
                        let set: HashSet<PathBuf> = camera_nodes.values().cloned().collect();
                        if let Ok(mut guard) = cameras.write() {
                            *guard = Some(set);
                        }
                        let users = webcam_users(cameras.clone()).await;
                        data.reconcile_visible(users)
                    }
                    Step::Event(event) => {
                        if matches!(event, PrivacyEvent::Webcam(_)) {
                            saw_webcam = true;
                        }
                        data.update(event);
                        true
                    }
                    Step::Reconcile => {
                        let snapshot = cameras.read().ok().and_then(|g| g.clone());
                        let users = webcam_users_snapshot(snapshot).await;
                        let mut changed = data.reconcile_visible(users);
                        if saw_webcam {
                            idle_ticks = 0;
                        } else if users == 0 {
                            idle_ticks = idle_ticks.saturating_add(1);
                            if idle_ticks >= 2 && data.decay_hidden() {
                                changed = true;
                            }
                        } else {
                            idle_ticks = 0;
                        }
                        saw_webcam = false;
                        changed
                    }
                    Step::PipewireGone => {
                        // At most one attempt per RETRY_DELAY.
                        if connected_at.elapsed() < RETRY_DELAY {
                            debug!("Lost the connection to PipeWire again");
                        } else {
                            warn!("Lost the connection to PipeWire, reconnecting");
                        }
                        pipewire = None;
                        next_attempt = connected_at + RETRY_DELAY;
                        // Keep last-known set across the gap.
                        data.forget_streams()
                    }
                    Step::Retry => false,
                    Step::WebcamGone => {
                        error!("Webcam listener exited");
                        webcam = Box::new(pending::<PrivacyEvent>().boxed());
                        // Restart with same shared set.
                        if let Ok(listener) = webcam_listener(cameras.clone()) {
                            webcam = listener;
                        }
                        false
                    }
                };

                if changed && output.send(data.clone()).await.is_err() {
                    return;
                }
            }
        })
    }
}

enum Step {
    Event(PrivacyEvent),
    PipewireGone,
    Retry,
    WebcamGone,
    Reconcile,
}

async fn next_pipewire_step(
    pipewire: &mut Option<UnboundedReceiver<PrivacyEvent>>,
    next_attempt: Instant,
) -> Step {
    match pipewire {
        Some(listener) => match listener.recv().await {
            Some(event) => Step::Event(event),
            None => Step::PipewireGone,
        },
        None => {
            sleep_until(next_attempt).await;
            Step::Retry
        }
    }
}

macro_rules! unwrap_or_send_err {
    ($constructor:expr, $tx:expr) => {
        match $constructor {
            Ok(val) => val,
            Err(e) => {
                let _ = $tx.send(Err(anyhow::Error::from(e)));
                return;
            }
        }
    };
}

async fn create_pipewire_listener() -> anyhow::Result<UnboundedReceiver<PrivacyEvent>> {
    let (tx, rx) = unbounded_channel::<PrivacyEvent>();
    let (boot_tx, boot_rx) = tokio::sync::oneshot::channel::<Result<(), anyhow::Error>>();

    thread::spawn(move || {
        let mainloop = unwrap_or_send_err!(MainLoopRc::new(None), boot_tx);
        let context = unwrap_or_send_err!(ContextBox::new(mainloop.loop_(), None), boot_tx);
        let core = unwrap_or_send_err!(context.connect(None), boot_tx);
        let registry = unwrap_or_send_err!(core.get_registry(), boot_tx);

        // A core error means the connection is gone: stop, so the service reconnects
        let _core_listener = core
            .add_listener_local()
            .error({
                let mainloop = mainloop.downgrade();
                move |id, _seq, res, message| {
                    if id == PW_ID_CORE {
                        warn!("PipeWire core error {res}: {message}");
                        if let Some(mainloop) = mainloop.upgrade() {
                            mainloop.quit();
                        }
                    }
                }
            })
            .register();

        let tracked_ids: Rc<RefCell<HashSet<u32>>> = Rc::new(RefCell::new(HashSet::new()));
        let camera_ids: Rc<RefCell<HashSet<u32>>> = Rc::new(RefCell::new(HashSet::new()));

        let _listener = registry
            .add_listener_local()
            .global({
                let tx = tx.clone();
                let tracked_ids = Rc::clone(&tracked_ids);
                let camera_ids = Rc::clone(&camera_ids);
                move |global| {
                    if let Some(props) = global.props {
                        let path = camera_path(
                            props.get("media.class"),
                            props.get("device.api"),
                            props.get("media.role"),
                            props.get("api.v4l2.cap.device-caps"),
                            props.get("api.v4l2.cap.capabilities"),
                            props.get("api.v4l2.path"),
                            props.get("object.path"),
                        );
                        if let Some(path) = path {
                            debug!("New camera source: {global:?} -> {}", path.display());
                            camera_ids.borrow_mut().insert(global.id);
                            let _ = tx.send(PrivacyEvent::CameraAdded {
                                id: global.id,
                                path,
                            });
                        }
                        if let Some(media) = props
                            .get("media.class")
                            .filter(|v| v == &"Stream/Input/Video" || v == &"Stream/Input/Audio")
                            // ashell's own visualizer captures the sink monitor, not a mic
                            && props.get("node.name") != Some("cava")
                        {
                            debug!("New global: {global:?}");
                            tracked_ids.borrow_mut().insert(global.id);
                            let target_object = props
                                .get("target.object")
                                .or_else(|| props.get("node.target"));
                            let media = if media == "Stream/Input/Video" {
                                let is_camera = video_consumer_is_camera(
                                    props.get("media.role"),
                                    target_object,
                                    &camera_ids.borrow(),
                                );
                                if is_camera {
                                    Media::Camera
                                } else {
                                    Media::Video
                                }
                            } else {
                                Media::Audio
                            };
                            let _ = tx.send(PrivacyEvent::AddNode(ApplicationNode {
                                id: global.id,
                                media,
                            }));
                        }
                    }
                }
            })
            .global_remove({
                let tx = tx.clone();
                let tracked_ids = Rc::clone(&tracked_ids);
                let camera_ids = Rc::clone(&camera_ids);
                move |id| {
                    if tracked_ids.borrow_mut().remove(&id) {
                        debug!("Remove tracked global: {id}");
                        let _ = tx.send(PrivacyEvent::RemoveNode(id));
                    }
                    if camera_ids.borrow_mut().remove(&id) {
                        debug!("Remove camera source: {id}");
                        let _ = tx.send(PrivacyEvent::CameraRemoved { id });
                    }
                }
            })
            .register();

        if boot_tx.send(Ok(())).is_err() {
            return;
        }
        mainloop.run();

        debug!("Pipewire mainloop exited");
    });

    match boot_rx.await {
        Ok(Ok(())) => Ok(rx),
        Ok(Err(e)) => Err(e),
        Err(recv_err) => Err(anyhow::anyhow!(
            "pipewire thread exited before boot could finish: {recv_err}"
        )),
    }
}

/// Every /dev/video*, USB cams number above built-in ones.
fn webcam_device_paths() -> Vec<PathBuf> {
    fs::read_dir(DEV_DIR)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| is_webcam_device(p))
                .collect()
        })
        .unwrap_or_default()
}

fn is_webcam_device(path: &Path) -> bool {
    path.parent() == Some(Path::new(DEV_DIR))
        && path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("video"))
}

fn webcam_watch_mask() -> WatchMask {
    WatchMask::CLOSE_WRITE | WatchMask::CLOSE_NOWRITE | WatchMask::OPEN
}

fn webcam_listener(cameras: Arc<RwLock<Option<HashSet<PathBuf>>>>) -> anyhow::Result<WebcamEvents> {
    let inotify = Inotify::init()?;
    let mut watches = inotify.watches();
    let mut wd_to_path = HashMap::new();

    for path in webcam_device_paths() {
        match watches.add(&path, webcam_watch_mask()) {
            Ok(wd) => {
                wd_to_path.insert(wd, path);
            }
            Err(err) => {
                warn!("Failed to watch {}: {err}", path.display());
            }
        }
    }
    // Hotplugged nodes: root-only at CREATE, watchable at ATTRIB.
    let dev_wd = watches.add(DEV_DIR, WatchMask::CREATE | WatchMask::ATTRIB)?;

    let buffer = [0; 1024];
    let filter_cameras = cameras.clone();
    // true = open, false = close; non-cameras dropped before batching.
    let opens = inotify
        .into_event_stream(buffer)?
        .filter_map(move |event| {
            let result = match event {
                Ok(event) => {
                    debug!("Webcam event: {event:?}");
                    if event.wd == dev_wd {
                        if let Some(name) = event.name.as_ref()
                            && name.to_string_lossy().starts_with("video")
                        {
                            let path = Path::new(DEV_DIR).join(name);
                            // Expected to fail until udev grants access.
                            if let Ok(wd) = watches.add(&path, webcam_watch_mask()) {
                                wd_to_path.insert(wd, path);
                            } else {
                                debug!("Not watching {path:?} yet");
                            }
                        }
                        None
                    } else if !is_camera_event(&event.wd, &wd_to_path, &filter_cameras) {
                        None
                    } else if event.mask.contains(EventMask::OPEN) {
                        Some(true)
                    } else if event
                        .mask
                        .intersects(EventMask::CLOSE_WRITE | EventMask::CLOSE_NOWRITE)
                    {
                        Some(false)
                    } else {
                        None
                    }
                }
                _ => None,
            };
            async move { result }
        })
        .boxed();

    Ok(Box::new(
        futures::stream::unfold(opens, move |mut opens| {
            let cameras = cameras.clone();
            async move {
                let mut batch = WebcamBatch::default();
                batch.add(opens.next().await?);
                // Never hold the update past the batch max.
                let deadline = Instant::now() + WEBCAM_BATCH_MAX;
                loop {
                    while Instant::now() < deadline
                        && let Ok(Some(open)) = timeout(WEBCAM_QUIET, opens.next()).await
                    {
                        batch.add(open);
                    }
                    batch.users = webcam_users(cameras.clone()).await;
                    if Instant::now() >= deadline {
                        break;
                    }
                    // An event from during the count may or may not be in it:
                    // take it into the batch and count again.
                    match opens.next().now_or_never() {
                        Some(Some(open)) => batch.add(open),
                        _ => break,
                    }
                }
                Some((PrivacyEvent::Webcam(batch), opens))
            }
        })
        .boxed(),
    ))
}

/// True when an inotify open/close is worth batching: always while the
/// camera set is unknown, otherwise only for classified camera devices.
fn is_camera_event(
    wd: &inotify::WatchDescriptor,
    wd_to_path: &HashMap<inotify::WatchDescriptor, PathBuf>,
    cameras: &RwLock<Option<HashSet<PathBuf>>>,
) -> bool {
    let Some(path) = wd_to_path.get(wd) else {
        // Watched directly but untracked: do not drop a possible camera.
        debug!("Webcam event on unknown watch, keeping it");
        return true;
    };
    match cameras.read() {
        Ok(guard) => match &*guard {
            None => true,
            Some(set) => set.contains(path),
        },
        Err(_) => true,
    }
}

/// Open file descriptors on camera devices, counted in one pass over /proc.
/// While the set is unknown every `/dev/video*` counts (degraded); once
/// PipeWire reported, only classified cameras count. Processes of other
/// users are not readable there, so they are not counted. 0 if the count
/// fails.
async fn webcam_users(cameras: Arc<RwLock<Option<HashSet<PathBuf>>>>) -> i32 {
    let snapshot = cameras.read().ok().and_then(|g| g.clone());
    webcam_users_snapshot(snapshot).await
}

async fn webcam_users_snapshot(cameras: Option<HashSet<PathBuf>>) -> i32 {
    // The pass over /proc takes a while: keep it off the async task.
    let self_pid = std::process::id();
    tokio::task::spawn_blocking(move || count_camera_fds(cameras, self_pid))
        .await
        .unwrap_or_default()
}

fn count_camera_fds(cameras: Option<HashSet<PathBuf>>, self_pid: u32) -> i32 {
    let mut used_by = 0;
    if let Ok(entries) = fs::read_dir("/proc") {
        for entry in entries.flatten() {
            let pid = entry
                .file_name()
                .to_string_lossy()
                .parse::<u32>()
                .unwrap_or(0);
            // Never count our own probes (e.g. a future QUERYCAP open).
            if pid == self_pid {
                continue;
            }
            // Entries that aren't processes have no fd directory
            if let Ok(fd_entries) = fs::read_dir(entry.path().join("fd")) {
                for fd_entry in fd_entries.flatten() {
                    if let Ok(link_path) = fs::read_link(fd_entry.path())
                        && should_count_fd(&link_path, cameras.as_ref())
                    {
                        used_by += 1;
                    }
                }
            }
        }
    }

    used_by
}

fn should_count_fd(link: &Path, cameras: Option<&HashSet<PathBuf>>) -> bool {
    match cameras {
        None => is_webcam_device(link),
        Some(set) => set.contains(link),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(visible: i32, hidden: i32) -> PrivacyData {
        PrivacyData {
            nodes: Vec::new(),
            webcam_access: visible,
            webcam_hidden: hidden,
        }
    }

    fn batch(opens: i32, closes: i32, users: i32) -> WebcamBatch {
        WebcamBatch {
            opens,
            closes,
            users,
        }
    }

    #[test]
    fn a_visible_user_is_counted_from_proc() {
        let mut data = data(0, 0);
        data.webcam_batch(batch(1, 0, 1));
        assert_eq!(data, self::data(1, 0));
        data.webcam_batch(batch(0, 1, 0));
        assert!(!data.webcam_access());
    }

    #[test]
    fn a_burst_with_merged_closes_ends_unused() {
        let mut data = data(0, 0);
        data.webcam_batch(batch(5, 3, 0));
        assert!(!data.webcam_access());
    }

    #[test]
    fn a_lone_open_proc_does_not_show_is_hidden_until_its_close() {
        let mut data = data(0, 0);
        data.webcam_batch(batch(1, 0, 0));
        assert_eq!(data, self::data(0, 1));
        data.webcam_batch(batch(0, 1, 0));
        assert!(!data.webcam_access());
    }

    #[test]
    fn a_hidden_user_survives_the_probes_of_others() {
        let mut data = data(0, 1);
        data.webcam_batch(batch(1, 1, 0));
        data.webcam_batch(batch(4, 2, 0));
        assert_eq!(data, self::data(0, 1));
        // a visible user comes and goes
        data.webcam_batch(batch(1, 0, 1));
        data.webcam_batch(batch(0, 1, 0));
        assert_eq!(data, self::data(0, 1));
    }

    #[test]
    fn a_hidden_close_among_other_events_is_seen() {
        let mut data = data(1, 1);
        data.webcam_batch(batch(1, 2, 1));
        assert_eq!(data, self::data(1, 0));
    }

    fn path(
        media_class: Option<&str>,
        device_api: Option<&str>,
        role: Option<&str>,
        device_caps: Option<&str>,
        capabilities: Option<&str>,
        api_path: Option<&str>,
        object_path: Option<&str>,
    ) -> Option<PathBuf> {
        camera_path(
            media_class,
            device_api,
            role,
            device_caps,
            capabilities,
            api_path,
            object_path,
        )
    }

    #[test]
    fn a_pipewire_camera_source_yields_its_device() {
        assert_eq!(
            path(
                Some("Video/Source"),
                Some("v4l2"),
                Some("Camera"),
                Some("0x05200001"),
                None,
                Some("/dev/video50"),
                Some("v4l2:/dev/video50"),
            ),
            Some(PathBuf::from("/dev/video50"))
        );
    }

    #[test]
    fn a_capture_capable_source_without_role_is_a_camera() {
        assert_eq!(
            path(
                Some("Video/Source"),
                Some("v4l2"),
                None,
                Some("0x05200001"),
                None,
                Some("/dev/video0"),
                None,
            ),
            Some(PathBuf::from("/dev/video0"))
        );
    }

    #[test]
    fn codecs_and_isp_devices_are_not_cameras() {
        // Role claims Camera but caps say M2M only: caps win over the hint.
        assert_eq!(
            path(
                Some("Video/Source"),
                Some("v4l2"),
                Some("Camera"),
                Some("0x04204000"),
                None,
                Some("/dev/video8"),
                None,
            ),
            None
        );

        assert_eq!(
            path(
                Some("Video/Source"),
                Some("v4l2"),
                None,
                Some("0x04204000"),
                None,
                Some("/dev/video9"),
                None,
            ),
            None
        );

        assert_eq!(
            path(
                Some("Video/Device"),
                Some("v4l2"),
                Some("Camera"),
                None,
                None,
                Some("/dev/video50"),
                None,
            ),
            None
        );

        assert_eq!(
            path(
                Some("Stream/Input/Video"),
                Some("v4l2"),
                None,
                None,
                None,
                Some("/dev/video50"),
                None,
            ),
            None
        );
    }

    #[test]
    fn the_path_falls_back_to_object_path() {
        assert_eq!(
            path(
                Some("Video/Source"),
                Some("v4l2"),
                Some("Camera"),
                None,
                None,
                None,
                Some("v4l2:/dev/video12"),
            ),
            Some(PathBuf::from("/dev/video12"))
        );
    }

    #[test]
    fn caps_parser_handles_hex_with_and_without_prefix() {
        assert_eq!(parse_device_caps("0x05200001"), Some(0x0520_0001));
        assert_eq!(parse_device_caps("0X04204000"), Some(0x0420_4000));
        assert_eq!(parse_device_caps("bad"), None);
        assert!(is_capture_caps(0x0520_0001));
        assert!(!is_capture_caps(0x0420_4000));
        assert!(!is_capture_caps(0u32));
    }

    #[test]
    fn only_classified_devices_are_counted() {
        let set: HashSet<PathBuf> = [PathBuf::from("/dev/video50")].into_iter().collect();
        assert!(should_count_fd(Path::new("/dev/video50"), Some(&set)));
        assert!(!should_count_fd(Path::new("/dev/video0"), Some(&set)));
        // Unknown set degrades to the historical all-video behavior.
        assert!(should_count_fd(Path::new("/dev/video0"), None));
        assert!(!should_count_fd(Path::new("/dev/snd0"), None));
    }

    #[test]
    fn reconcile_overwrites_a_stale_visible_count() {
        let mut stale = data(1, 0);
        assert!(stale.reconcile_visible(0));
        assert_eq!(stale, self::data(0, 0));
        assert!(!stale.reconcile_visible(0));

        let mut missed = data(0, 0);
        assert!(missed.reconcile_visible(1));
        assert!(missed.webcam_access());
    }

    #[test]
    fn hidden_decays_when_uncorroborated() {
        let mut stale = data(0, 2);
        assert!(stale.decay_hidden());
        assert_eq!(stale, self::data(0, 0));
        assert!(!stale.decay_hidden());
    }

    #[test]
    fn a_camera_set_change_reclassifies_counts() {
        // WirePlumber holds /dev/video0: with the classified set it is not
        // counted, without a set (PipeWire down) it is.
        let set: HashSet<PathBuf> = [PathBuf::from("/dev/video50")].into_iter().collect();
        assert!(!should_count_fd(Path::new("/dev/video0"), Some(&set)));
        assert!(should_count_fd(Path::new("/dev/video0"), None));
    }

    #[test]
    fn a_video_consumer_is_a_camera_by_role_or_target() {
        let cameras: HashSet<u32> = [89].into_iter().collect();
        // pw-record camera consumer.
        assert!(video_consumer_is_camera(
            Some("Camera"),
            Some("89"),
            &cameras
        ));
        assert!(video_consumer_is_camera(Some("Camera"), None, &cameras));
        assert!(video_consumer_is_camera(None, Some("89"), &cameras));
        // Screen consumer points elsewhere.
        assert!(!video_consumer_is_camera(
            Some("Screen"),
            Some("200"),
            &cameras
        ));
        assert!(!video_consumer_is_camera(None, Some("200"), &cameras));
        assert!(!video_consumer_is_camera(None, None, &cameras));
    }

    #[test]
    fn a_camera_consumer_shows_webcam_not_screenshare() {
        let mut data = PrivacyData::new(
            vec![ApplicationNode {
                id: 97,
                media: Media::Camera,
            }],
            0,
        );
        assert!(data.webcam_access());
        assert!(!data.screenshare_access());
        assert!(!data.microphone_access());
        assert!(!data.no_access());

        let mut screen = PrivacyData::new(
            vec![ApplicationNode {
                id: 98,
                media: Media::Video,
            }],
            0,
        );
        assert!(!screen.webcam_access());
        assert!(screen.screenshare_access());
        // Direct capture without a consumer still shows via fds.
        screen = PrivacyData::new(Vec::new(), 1);
        assert!(screen.webcam_access());
        assert!(!screen.screenshare_access());
    }
}
