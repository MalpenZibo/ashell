use super::{ReadOnlyService, Service, ServiceEvent};
use ashell_services::bluetooth::{Bluetooth, BluetoothData};
use iced::{Subscription, Task, futures::StreamExt, stream::channel};
use log::{info, warn};
use std::{any::TypeId, ops::Deref};

pub use ashell_services::bluetooth::{BluetoothCommand, BluetoothDevice, BluetoothState};

#[derive(Debug, Clone)]
pub struct BluetoothService {
    handle: Bluetooth,
    data: BluetoothData,
}

impl Deref for BluetoothService {
    type Target = BluetoothData;

    fn deref(&self) -> &Self::Target {
        &self.data
    }
}

impl ReadOnlyService for BluetoothService {
    type UpdateEvent = BluetoothData;
    type Error = ();

    fn update(&mut self, event: Self::UpdateEvent) {
        self.data = event;
    }

    fn subscribe() -> Subscription<ServiceEvent<Self>> {
        Subscription::run_with(TypeId::of::<Self>(), |_| {
            channel(100, async |output| {
                super::pump_service(
                    "Bluetooth service",
                    output,
                    Bluetooth::connect,
                    |handle: &Bluetooth| handle.updates().boxed(),
                    |handle: &Bluetooth| {
                        let handle = handle.clone();
                        let mut initialized = false;
                        move |data: BluetoothData| {
                            if initialized {
                                Some(ServiceEvent::Update(data))
                            } else {
                                initialized = true;
                                info!("Bluetooth service initialized");
                                Some(ServiceEvent::Init(BluetoothService {
                                    handle: handle.clone(),
                                    data,
                                }))
                            }
                        }
                    },
                )
                .await;
            })
        })
    }
}

impl Service for BluetoothService {
    type Command = BluetoothCommand;

    fn command(&mut self, command: Self::Command) -> Task<ServiceEvent<Self>> {
        let handle = self.handle.clone();

        Task::future(async move {
            if let Err(err) = handle.execute(command).await {
                warn!("Bluetooth command failed: {err}");
            }
        })
        .discard()
    }
}
