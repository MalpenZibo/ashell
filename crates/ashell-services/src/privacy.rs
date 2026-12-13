use crate::{retry::RETRY_DELAY, stream::channel};
use futures::{FutureExt, SinkExt, Stream, StreamExt, select, stream::pending};
use inotify::{EventMask, Inotify, WatchMask};
use log::{debug, error, info, warn};
use pipewire::{context::ContextBox, core::PW_ID_CORE, main_loop::MainLoopRc};
use std::{
    cell::RefCell,
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    thread,
    time::Duration,
};
use tokio::{
    sync::mpsc::{UnboundedReceiver, unbounded_channel},
    time::{Instant, sleep_until, timeout},
};

const DEV_DIR: &str = "/dev";
/// Webcam events closer together than this are handled as one batch.
const WEBCAM_QUIET: Duration = Duration::from_millis(50);
const WEBCAM_BATCH_MAX: Duration = Duration::from_secs(1);

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Media {
    Video,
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
        }
    }

    /// The count comes from /proc, not from adding up events: inotify merges
    /// identical back-to-back events, so a burst of probes can lose a close
    /// and leave a counter stuck above 0.
    ///
    /// Events only tell about the opens /proc hides: what they add up to,
    /// minus what /proc shows, is hidden. That sum can't be trusted when
    /// events were merged, so the hidden count grows only on an open that
    /// came alone.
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
}

/// Webcam events that arrived together, and the users /proc showed once
/// they were over.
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

    /// Yields the current state first, then a snapshot after every change.
    /// Without PipeWire, streams are reported as unused while the connection
    /// is retried; the webcam is followed either way.
    pub fn updates(&self) -> impl Stream<Item = PrivacyData> + Send + 'static {
        channel(100, |mut output| async move {
            let mut webcam = webcam_listener().unwrap_or_else(|err| {
                warn!("Failed to connect to webcam: {err}");
                Box::new(pending::<PrivacyEvent>().boxed())
            });

            let mut data = PrivacyData::new(Vec::new(), webcam_users().await);
            if output.send(data.clone()).await.is_err() {
                return;
            }

            let mut pipewire = None;
            let mut next_attempt = Instant::now();
            let mut connected_at = Instant::now();
            let mut unavailable = false;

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
                };

                let changed = match step {
                    Step::Event(event) => {
                        data.update(event);
                        true
                    }
                    Step::PipewireGone => {
                        // At most one attempt per RETRY_DELAY: a socket that accepts and
                        // then drops the session would otherwise reconnect in a busy loop
                        if connected_at.elapsed() < RETRY_DELAY {
                            debug!("Lost the connection to PipeWire again");
                        } else {
                            warn!("Lost the connection to PipeWire, reconnecting");
                        }
                        pipewire = None;
                        next_attempt = connected_at + RETRY_DELAY;
                        data.forget_streams()
                    }
                    Step::Retry => false,
                    Step::WebcamGone => {
                        error!("Webcam listener exited");
                        webcam = Box::new(pending::<PrivacyEvent>().boxed());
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

        let _listener = registry
            .add_listener_local()
            .global({
                let tx = tx.clone();
                let tracked_ids = Rc::clone(&tracked_ids);
                move |global| {
                    if let Some(props) = global.props
                        && let Some(media) = props
                            .get("media.class")
                            .filter(|v| v == &"Stream/Input/Video" || v == &"Stream/Input/Audio")
                        // ashell's own visualizer captures the sink monitor, not a mic
                        && props.get("node.name") != Some("cava")
                    {
                        debug!("New global: {global:?}");
                        tracked_ids.borrow_mut().insert(global.id);
                        let _ = tx.send(PrivacyEvent::AddNode(ApplicationNode {
                            id: global.id,
                            media: if media == "Stream/Input/Video" {
                                Media::Video
                            } else {
                                Media::Audio
                            },
                        }));
                    }
                }
            })
            .global_remove({
                let tx = tx.clone();
                move |id| {
                    if tracked_ids.borrow_mut().remove(&id) {
                        debug!("Remove tracked global: {id}");
                        let _ = tx.send(PrivacyEvent::RemoveNode(id));
                    }
                }
            })
            .register();

        // The thread owns the loop (Rc-based, !Send), so shutdown can't come
        // from the async side: poll the receiver from inside the loop instead.
        // `is_closed` holds once every receiver is gone.
        let shutdown = {
            let tx = tx.clone();
            let weak = mainloop.downgrade();
            mainloop.loop_().add_timer(move |_| {
                if tx.is_closed()
                    && let Some(mainloop) = weak.upgrade()
                {
                    mainloop.quit();
                }
            })
        };
        let _ = shutdown.update_timer(Some(Duration::from_secs(1)), Some(Duration::from_secs(1)));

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

/// Every V4L2 node, not just /dev/video0: a USB webcam next to a built-in
/// one gets a higher number.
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

fn webcam_listener() -> anyhow::Result<WebcamEvents> {
    let inotify = Inotify::init()?;
    let mut watches = inotify.watches();

    for path in webcam_device_paths() {
        if let Err(err) = watches.add(&path, webcam_watch_mask()) {
            warn!("Failed to watch {}: {err}", path.display());
        }
    }
    // Webcams plugged in later get a watch once udev grants access: the node
    // is created root-only, so the CREATE watch fails and ATTRIB retries it.
    let dev_wd = watches.add(DEV_DIR, WatchMask::CREATE | WatchMask::ATTRIB)?;

    let buffer = [0; 1024];
    // true for an open, false for a close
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
                            if let Err(err) = watches.add(&path, webcam_watch_mask()) {
                                debug!("Not watching {} yet: {err}", path.display());
                            }
                        }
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
        futures::stream::unfold(opens, |mut opens| async move {
            let mut batch = WebcamBatch::default();
            batch.add(opens.next().await?);
            // Events that never pause must not hold the update back for good.
            let deadline = Instant::now() + WEBCAM_BATCH_MAX;
            loop {
                while Instant::now() < deadline
                    && let Ok(Some(open)) = timeout(WEBCAM_QUIET, opens.next()).await
                {
                    batch.add(open);
                }
                batch.users = webcam_users().await;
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
        })
        .boxed(),
    ))
}

/// Open file descriptors on any V4L2 node, counted in one pass over /proc.
/// Processes of other users are not readable there, so they are not counted.
/// 0 if the count fails.
async fn webcam_users() -> i32 {
    // The pass over /proc takes a while: keep it off the async task.
    tokio::task::spawn_blocking(count_webcam_fds)
        .await
        .unwrap_or_default()
}

fn count_webcam_fds() -> i32 {
    let mut used_by = 0;
    if let Ok(entries) = fs::read_dir("/proc") {
        for entry in entries.flatten() {
            // Entries that aren't processes have no fd directory
            if let Ok(fd_entries) = fs::read_dir(entry.path().join("fd")) {
                for fd_entry in fd_entries.flatten() {
                    if let Ok(link_path) = fs::read_link(fd_entry.path())
                        && is_webcam_device(&link_path)
                    {
                        used_by += 1;
                    }
                }
            }
        }
    }

    used_by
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
}
