//! The services of `ashell-services` as signals: each one connected once,
//! its latest snapshot kept in a signal, its commands run off the UI thread.

use std::future::Future;

use ashell_services::airplane::{Airplane, AirplaneCommand, AirplaneData};
use ashell_services::audio::{Audio, AudioCommand, AudioData};
use ashell_services::bluetooth::{Bluetooth, BluetoothCommand, BluetoothData};
use ashell_services::brightness::{Brightness, BrightnessCommand, BrightnessData};
use ashell_services::network::{
    Network, NetworkCommand, NetworkData, PasswordReply, PasswordRequest, PasswordRequestId,
    PskOutcome,
};
use ashell_services::privacy::{Privacy, PrivacyData};
use ashell_services::upower::{UPower, UPowerCommand, UPowerData};
use futures::future::{Either, ready};
use futures::stream::{self, FuturesUnordered, Stream, StreamExt};
use guido::prelude::*;
use tokio::sync::watch;

/// What every service offers: a connection, its snapshots, its commands.
pub trait Backend: Clone + Send + Sync + 'static {
    type Data: Clone + PartialEq + Default + Send + Sync + 'static;
    type Command: Send + 'static;

    /// Commands that set a value, as a slider's drag does: run one at a time,
    /// and of those sent meanwhile only the last, so the last one sent wins.
    const LATEST: bool = false;

    fn connect() -> impl Future<Output = anyhow::Result<Self>> + Send;

    fn updates(&self) -> impl Stream<Item = Self::Data> + Send + 'static;

    fn execute(&self, command: Self::Command) -> impl Future<Output = anyhow::Result<()>> + Send;
}

macro_rules! backend {
    ($service:ty => $data:ty, $command:ty $(, latest = $latest:literal)?) => {
        impl Backend for $service {
            type Data = $data;
            type Command = $command;
            $(const LATEST: bool = $latest;)?

            async fn connect() -> anyhow::Result<Self> {
                <$service>::connect().await
            }

            fn updates(&self) -> impl Stream<Item = $data> + Send + 'static {
                <$service>::updates(self)
            }

            async fn execute(&self, command: $command) -> anyhow::Result<()> {
                <$service>::execute(self, command).await
            }
        }
    };
}

backend!(Airplane => AirplaneData, AirplaneCommand);
backend!(Bluetooth => BluetoothData, BluetoothCommand);
backend!(Brightness => Option<BrightnessData>, BrightnessCommand, latest = true);
backend!(UPower => UPowerData, UPowerCommand);

/// Its commands only queue for the server's thread: they do not wait.
impl Backend for Audio {
    type Data = AudioData;
    type Command = AudioCommand;

    async fn connect() -> anyhow::Result<Self> {
        Audio::connect().await
    }

    fn updates(&self) -> impl Stream<Item = AudioData> + Send + 'static {
        Audio::updates(self)
    }

    async fn execute(&self, command: AudioCommand) -> anyhow::Result<()> {
        Audio::execute(self, command)
    }
}

/// It only reports: nothing is asked of it.
impl Backend for Privacy {
    type Data = PrivacyData;
    type Command = std::convert::Infallible;

    async fn connect() -> anyhow::Result<Self> {
        Privacy::connect().await
    }

    fn updates(&self) -> impl Stream<Item = PrivacyData> + Send + 'static {
        Privacy::updates(self)
    }

    async fn execute(&self, command: Self::Command) -> anyhow::Result<()> {
        match command {}
    }
}

/// The network, and the Wi-Fi passwords its daemon waits for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NetworkState {
    /// `None` while neither NetworkManager nor iwd runs.
    pub data: Option<NetworkData>,
    pub password_requests: Vec<PasswordRequest>,
}

/// A command, the answer to a password request, or whether to listen for
/// them.
pub enum NetworkCall {
    Command(NetworkCommand),
    Reply(PasswordRequestId, PasswordReply),
    /// Listening makes the handle NetworkManager's secret agent and iwd's,
    /// which then wait for the user: as ashell, only while a bar can show
    /// the requests. Off until asked.
    Listen(bool),
    /// Reads the passphrase of the Wi-Fi network in use, of this SSID, to
    /// share it: `None` when it could not be read.
    ReadPsk(
        String,
        futures::channel::oneshot::Sender<Option<PskOutcome>>,
    ),
}

/// The network's handle, and whether its password requests are listened to.
#[derive(Clone)]
pub struct NetworkLink {
    network: Network,
    listen: watch::Sender<bool>,
}

/// The password requests while listened to, none while not.
fn password_requests(
    network: Network,
    mut listen: watch::Receiver<bool>,
) -> impl Stream<Item = Vec<PasswordRequest>> + Send + 'static {
    listen.mark_changed();

    stream::unfold((network, listen), |(network, mut listen)| async move {
        listen.changed().await.ok()?;
        let on = *listen.borrow_and_update();
        let mut change = listen.clone();
        let requests = if on {
            network
                .password_requests()
                .take_until(async move {
                    let _ = change.changed().await;
                })
                .boxed()
        } else {
            stream::iter([Vec::new()]).boxed()
        };

        Some((requests, (network, listen)))
    })
    .flatten()
}

/// Its password requests and its commands on one handle: the daemon asks
/// that handle's agent, and a passphrase given to a connection goes to it.
impl Backend for NetworkLink {
    type Data = NetworkState;
    type Command = NetworkCall;

    async fn connect() -> anyhow::Result<Self> {
        Ok(Self {
            network: Network::connect().await?,
            listen: watch::Sender::default(),
        })
    }

    fn updates(&self) -> impl Stream<Item = NetworkState> + Send + 'static {
        let data = self.network.updates().map(Either::Left);
        let requests =
            password_requests(self.network.clone(), self.listen.subscribe()).map(Either::Right);

        stream::select(data, requests).scan(NetworkState::default(), |state, change| {
            match change {
                Either::Left(data) => state.data = data,
                Either::Right(requests) => state.password_requests = requests,
            }
            ready(Some(state.clone()))
        })
    }

    async fn execute(&self, call: NetworkCall) -> anyhow::Result<()> {
        match call {
            NetworkCall::Command(command) => self.network.execute(command).await,
            NetworkCall::Reply(id, reply) => {
                self.network.reply_password(id, reply);
                Ok(())
            }
            NetworkCall::Listen(on) => {
                self.listen.send_replace(on);
                Ok(())
            }
            NetworkCall::ReadPsk(ssid, answer) => {
                let outcome = self.network.read_psk(&ssid).await;
                let _ = answer.send(outcome.as_ref().ok().cloned());

                outcome.map(|_| ())
            }
        }
    }
}

/// A service as the UI sees it: its latest snapshot, the default one until
/// the first comes, and where its commands go.
pub struct Linked<B: Backend> {
    pub data: Signal<B::Data>,
    pub commands: Service<B::Command>,
}

impl<B: Backend> Clone for Linked<B> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<B: Backend> Copy for Linked<B> {}

/// Connects `B` for as long as the scope lives.
///
/// Commands run side by side, polled by the task that reads the snapshots,
/// so a long one (a discovery) holds nothing up. Those sent before the
/// connection is up wait for it, and go with it if it fails.
pub fn link<B: Backend>() -> Linked<B> {
    let data = create_signal(B::Data::default());
    let writer = data.writer();
    let name = std::any::type_name::<B>();

    let commands = create_service::<B::Command, _, _>(move |mut rx, _| async move {
        let backend = match B::connect().await {
            Ok(backend) => backend,
            Err(err) => {
                log::error!("{name}: not connected: {err}");
                return;
            }
        };

        let mut updates = std::pin::pin!(backend.updates());
        let mut running = FuturesUnordered::new();
        let mut waiting = None;
        let execute = |command| {
            let backend = backend.clone();

            async move { backend.execute(command).await }
        };

        loop {
            tokio::select! {
                update = updates.next() => match update {
                    Some(update) => writer.set(update),
                    None => break,
                },
                command = rx.recv() => match command {
                    Some(command) if B::LATEST && !running.is_empty() => waiting = Some(command),
                    Some(command) => running.push(execute(command)),
                    None => break,
                },
                Some(result) = running.next(), if !running.is_empty() => {
                    if let Err(err) = result {
                        log::warn!("{name}: a command failed: {err}");
                    }
                    if let Some(command) = waiting.take() {
                        running.push(execute(command));
                    }
                }
            }
        }
    });

    Linked {
        data: data.read_only(),
        commands,
    }
}

/// `data` for good, its commands going nowhere: for pictures.
#[cfg(test)]
pub fn fixed<B: Backend>(data: B::Data) -> Linked<B> {
    Linked {
        data: create_signal(data).read_only(),
        commands: create_service::<B::Command, _, _>(|_, _| async {}),
    }
}

/// `data` as a test sets it, its commands kept in `calls`.
#[cfg(test)]
pub fn recorded<B: Backend>(
    data: Signal<B::Data>,
    calls: std::sync::Arc<std::sync::Mutex<Vec<B::Command>>>,
) -> Linked<B> {
    Linked {
        data,
        commands: create_service::<B::Command, _, _>(move |mut rx, _| async move {
            while let Some(command) = rx.recv().await {
                calls.lock().unwrap().push(command);
            }
        }),
    }
}
