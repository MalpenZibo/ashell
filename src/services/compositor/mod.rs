// To add a backend: expose `is_available`/`run_listener`/`execute_command` from
// a module (see `hyprland`/`niri`/`generic`), add a `CompositorChoice` variant,
// and wire it into `detect_backend`, `broadcaster_event_loop` and
// `execute_command` below.
pub mod generic;
pub mod hyprland;
pub mod mangowc;
pub mod niri;
pub mod types;
pub mod wayfire;

pub use self::types::{
    CompositorChoice, CompositorCommand, CompositorEvent, CompositorService, CompositorState,
    CompositorWindow,
};

use crate::services::{ReadOnlyService, Service, ServiceEvent};
use iced::futures::SinkExt;
use iced::{Subscription, Task, stream::channel};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use std::{any::TypeId, ops::Deref, sync::Mutex, sync::OnceLock};
use tokio::io::{AsyncBufRead, AsyncBufReadExt};
use tokio::sync::{OnceCell, broadcast};

const BROADCAST_CAPACITY: usize = 64;

static BROADCASTER: OnceCell<broadcast::Sender<ServiceEvent<CompositorService>>> =
    OnceCell::const_new();

static BACKEND: OnceLock<Option<CompositorChoice>> = OnceLock::new();

static COLLECT_WINDOW_CLASSES: AtomicBool = AtomicBool::new(false);

/// Latest state forwarded to subscribers, replayed to late/lagged ones.
static LATEST_STATE: OnceLock<Mutex<Option<Box<CompositorState>>>> = OnceLock::new();

/// Peer-controlled lines (Niri/Mango event streams) above this are refused.
pub(crate) const MAX_LINE_LEN: usize = 16 * 1024 * 1024;

fn lock_latest_state() -> std::sync::MutexGuard<'static, Option<Box<CompositorState>>> {
    LATEST_STATE
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn cache_latest_state(event: &ServiceEvent<CompositorService>) {
    if let ServiceEvent::Update(CompositorEvent::StateChanged(state)) = event {
        *lock_latest_state() = Some(state.clone());
    }
}

fn cached_latest_state() -> Option<Box<CompositorState>> {
    lock_latest_state().clone()
}

/// Read one `\n`-terminated line, erroring instead of growing `line`
/// without bound on a line longer than [`MAX_LINE_LEN`].
pub(crate) async fn read_line_capped<R>(reader: &mut R, line: &mut String) -> std::io::Result<usize>
where
    R: AsyncBufRead + Unpin,
{
    let mut bytes = Vec::new();
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            break;
        }
        let newline = available.iter().position(|&b| b == b'\n');
        let take = newline.map_or(available.len(), |i| i + 1);
        if bytes.len() + take > MAX_LINE_LEN {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("line exceeds {MAX_LINE_LEN} bytes"),
            ));
        }
        bytes.extend_from_slice(&available[..take]);
        let done = newline.is_some();
        reader.consume(take);
        if done {
            break;
        }
    }
    let read = bytes.len();
    line.push_str(
        &String::from_utf8(bytes)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?,
    );
    Ok(read)
}

pub fn set_collect_window_classes(enabled: bool) {
    COLLECT_WINDOW_CLASSES.store(enabled, Ordering::Relaxed);
}

pub fn should_collect_window_classes() -> bool {
    COLLECT_WINDOW_CLASSES.load(Ordering::Relaxed)
}

/// Subscribe to compositor events.  Initializes the broadcaster on first call.
async fn broadcaster_subscribe() -> broadcast::Receiver<ServiceEvent<CompositorService>> {
    BROADCASTER
        .get_or_init(|| async {
            let (tx, _) = broadcast::channel(BROADCAST_CAPACITY);
            tokio::spawn(broadcaster_event_loop(tx.clone()));
            tx
        })
        .await
        .subscribe()
}

async fn broadcaster_event_loop(tx: broadcast::Sender<ServiceEvent<CompositorService>>) {
    let Some(backend) = detect_backend() else {
        log::error!("No supported compositor backend found");
        let _ = tx.send(ServiceEvent::Error(
            "No supported compositor backend found".into(),
        ));
        return;
    };

    log::info!("Starting compositor event loop with {:?} backend", backend);

    // The sender in `BROADCASTER` is never dropped, so a backend that exits
    // (EOF/error) must be restarted here or subscribers hear nothing ever again.
    let mut backoff = Duration::from_secs(1);
    loop {
        // Forward through a private channel so the latest state can be
        // cached in one place, whatever backend produced it.
        let (inner_tx, mut inner_rx) = broadcast::channel(BROADCAST_CAPACITY);
        let forwarder_tx = tx.clone();
        let forwarder = tokio::spawn(async move {
            loop {
                match inner_rx.recv().await {
                    Ok(event) => {
                        cache_latest_state(&event);
                        let _ = forwarder_tx.send(event);
                    }
                    Err(broadcast::error::RecvError::Lagged(n)) => {
                        log::warn!("Compositor forwarder lagged by {n} messages");
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });

        let started = Instant::now();
        let result = match backend {
            CompositorChoice::Hyprland => hyprland::run_listener(&inner_tx).await,
            CompositorChoice::Niri => niri::run_listener(&inner_tx).await,
            CompositorChoice::Mango => mangowc::run_listener(&inner_tx).await,
            CompositorChoice::Wayfire => wayfire::run_listener(&inner_tx).await,
            CompositorChoice::Generic => generic::run_listener(&inner_tx).await,
        };
        drop(inner_tx);
        let _ = forwarder.await;

        match &result {
            Ok(()) => {
                log::warn!("Compositor listener with {backend:?} backend ended; restarting it");
            }
            Err(e) => {
                log::error!("Compositor event loop failed: {e}; restarting it");
                let _ = tx.send(ServiceEvent::Error(e.to_string()));
            }
        }

        if started.elapsed() >= Duration::from_secs(30) {
            backoff = Duration::from_secs(1);
        }
        log::info!("Restarting compositor listener in {backoff:?}");
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(5));
    }
}

fn detect_backend() -> Option<CompositorChoice> {
    *BACKEND.get_or_init(|| {
        if hyprland::is_available() {
            Some(CompositorChoice::Hyprland)
        } else if niri::is_available() {
            Some(CompositorChoice::Niri)
        } else if mangowc::is_available() {
            Some(CompositorChoice::Mango)
        } else if wayfire::is_available() {
            Some(CompositorChoice::Wayfire)
        } else if generic::is_available() {
            log::info!(
                "No dedicated compositor detected; using the generic Wayland backend. \
                 If you are on Hyprland, Niri, or Wayfire, check that its environment variables are exported."
            );
            Some(CompositorChoice::Generic)
        } else {
            None
        }
    })
}

impl Deref for CompositorService {
    type Target = CompositorState;
    fn deref(&self) -> &Self::Target {
        &self.state
    }
}

impl ReadOnlyService for CompositorService {
    type UpdateEvent = CompositorEvent;
    type Error = String;

    fn update(&mut self, event: Self::UpdateEvent) {
        match event {
            CompositorEvent::StateChanged(new_state) => {
                self.state = new_state;
            }
            CompositorEvent::ActionPerformed => {}
        }
    }

    fn subscribe() -> Subscription<ServiceEvent<Self>> {
        Subscription::run_with(TypeId::of::<Self>(), |_| {
            channel(10, async move |mut output| {
                let mut rx = broadcaster_subscribe().await;

                // Send an empty Init with the correct backend to new subscribers
                // - assumes detect_backend is cheap
                if let Some(backend) = detect_backend() {
                    let empty_init = CompositorService {
                        state: Box::new(CompositorState::default()),
                        backend,
                    };
                    if output.send(ServiceEvent::Init(empty_init)).await.is_err() {
                        log::debug!("Compositor subscriber disconnected before receiving Init");
                        return;
                    }
                }

                // Replay the latest known state: events are broadcast live
                // and a late subscriber would otherwise start from empty.
                if let Some(state) = cached_latest_state()
                    && output
                        .send(ServiceEvent::Update(CompositorEvent::StateChanged(state)))
                        .await
                        .is_err()
                {
                    log::debug!("Compositor subscriber disconnected before receiving state");
                    return;
                }

                loop {
                    match rx.recv().await {
                        Ok(event) => {
                            if output.send(event).await.is_err() {
                                log::debug!("Compositor subscriber disconnected");
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(n)) => {
                            log::warn!("Compositor subscriber lagged by {n} messages");
                            if let Some(state) = cached_latest_state()
                                && output
                                    .send(ServiceEvent::Update(CompositorEvent::StateChanged(
                                        state,
                                    )))
                                    .await
                                    .is_err()
                            {
                                log::debug!("Compositor subscriber disconnected");
                                break;
                            }
                        }
                        Err(broadcast::error::RecvError::Closed) => {
                            log::error!("Compositor broadcaster closed unexpectedly");
                            break;
                        }
                    }
                }
            })
        })
    }
}

impl Service for CompositorService {
    type Command = CompositorCommand;

    fn command(&mut self, command: Self::Command) -> Task<ServiceEvent<Self>> {
        let backend = self.backend;
        Task::perform(
            async move { execute_command(backend, command).await },
            |res| match res {
                Ok(()) => ServiceEvent::Update(CompositorEvent::ActionPerformed),
                Err(e) => ServiceEvent::Error(e),
            },
        )
    }
}

pub async fn focus_app_window(
    pid: Option<u32>,
    apps: Vec<String>,
    title: Option<String>,
) -> Result<(), String> {
    let backend =
        detect_backend().ok_or_else(|| "No supported compositor backend found".to_string())?;

    execute_command(
        backend,
        CompositorCommand::FocusAppWindow { pid, apps, title },
    )
    .await
}

/// Whether a window `title` shows `wanted`, e.g. a browser window whose active
/// tab plays the media titled `wanted`.
fn title_matches(title: Option<&str>, wanted: Option<&str>) -> bool {
    match (title, wanted) {
        (Some(title), Some(wanted)) if !wanted.is_empty() => title.contains(wanted),
        _ => false,
    }
}

/// Whether a window's app id or class is one of `apps`.
fn app_matches(app: Option<&str>, apps: &[String]) -> bool {
    app.is_some_and(|app| apps.iter().any(|a| a.eq_ignore_ascii_case(app)))
}

async fn execute_command(
    backend: CompositorChoice,
    command: CompositorCommand,
) -> Result<(), String> {
    match backend {
        CompositorChoice::Hyprland => hyprland::execute_command(command).await,
        CompositorChoice::Niri => niri::execute_command(command).await,
        CompositorChoice::Mango => mangowc::execute_command(command).await,
        CompositorChoice::Wayfire => wayfire::execute_command(command).await,
        CompositorChoice::Generic => generic::execute_command(command).await,
    }
    .map_err(|e| e.to_string())
}
