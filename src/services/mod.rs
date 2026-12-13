use iced::{
    Subscription, Task,
    futures::{SinkExt, Stream, StreamExt, channel::mpsc::Sender},
};
use log::{debug, error};
use std::{future::Future, pin::pin, time::Duration};

pub mod airplane;
pub mod audio;
pub mod bluetooth;
pub mod brightness;
pub mod compositor;
pub mod idle_inhibitor;
pub mod keyboard_locks;
pub mod logind;
pub mod mpris;
pub mod network;
pub mod notifications;
pub mod privacy;
pub mod tray;
pub mod upower;
pub mod xdg_icons;

/// The pid of the process behind the D-Bus connection `name`.
pub async fn connection_pid(conn: &zbus::Connection, name: &str) -> anyhow::Result<u32> {
    let dbus = zbus::fdo::DBusProxy::new(conn).await?;

    Ok(dbus
        .get_connection_unix_process_id(name.try_into()?)
        .await?)
}

#[derive(Debug, Clone)]
pub enum ServiceEvent<S: ReadOnlyService> {
    Init(S),
    Update(S::UpdateEvent),
    Error(S::Error),
}

pub trait Service: ReadOnlyService {
    type Command;

    fn command(&mut self, command: Self::Command) -> Task<ServiceEvent<Self>>;
}

pub trait ReadOnlyService: Sized {
    type UpdateEvent;
    type Error: Clone;

    fn update(&mut self, event: Self::UpdateEvent);

    fn subscribe() -> Subscription<ServiceEvent<Self>>;
}

/// How long a thin-wrapper service waits before reconnecting after its
/// connection failed or its update stream ended.
pub(crate) const SERVICE_RETRY_DELAY: Duration = Duration::from_secs(5);

/// Pumps one thin-wrapper service into `output`, reconnecting after
/// [`SERVICE_RETRY_DELAY`] when connecting fails or the update stream ends:
/// iced never respawns a finished subscription, so a pump that returns is
/// dead for good. `connect` opens a fresh handle, `updates` starts its
/// stream, and `handler` — built afresh per connection — maps each item to
/// the event to forward, or `None` to skip it; the first item usually maps
/// to `ServiceEvent::Init` and later ones to `ServiceEvent::Update`.
pub(crate) async fn pump_service<S, H, Fut, St, C, U, F, HF>(
    name: &'static str,
    mut output: Sender<ServiceEvent<S>>,
    mut connect: C,
    mut updates: U,
    mut handler: F,
) where
    S: ReadOnlyService,
    C: FnMut() -> Fut,
    Fut: Future<Output = anyhow::Result<H>>,
    U: FnMut(&H) -> St,
    St: Stream<Item = S::UpdateEvent> + Send,
    F: FnMut(&H) -> HF,
    HF: FnMut(S::UpdateEvent) -> Option<ServiceEvent<S>>,
{
    let mut failing = false;

    loop {
        let handle = match connect().await {
            Ok(handle) => handle,
            Err(err) => {
                // Log only the first failure of a streak at `error`: a bus
                // that is down at startup would otherwise spam every retry.
                if std::mem::replace(&mut failing, true) {
                    debug!("Failed to connect to {name}: {err}");
                } else {
                    error!("Failed to connect to {name}: {err}");
                }
                tokio::time::sleep(SERVICE_RETRY_DELAY).await;
                continue;
            }
        };
        failing = false;

        let mut updates = pin!(updates(&handle));
        let mut handler = handler(&handle);
        while let Some(item) = updates.next().await {
            let Some(event) = handler(item) else {
                continue;
            };
            if output.send(event).await.is_err() {
                return;
            }
        }

        debug!("{name} update stream ended, reconnecting in {SERVICE_RETRY_DELAY:?}");
        tokio::time::sleep(SERVICE_RETRY_DELAY).await;
    }
}
