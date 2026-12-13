use super::{ReadOnlyService, Service, ServiceEvent};
use crate::components::icons::StaticIcon;
use ashell_services::airplane::Airplane;
use iced::{Subscription, Task, futures::StreamExt, stream::channel};
use log::warn;
use std::{any::TypeId, ops::Deref};

pub use ashell_services::airplane::{AirplaneCommand, AirplaneData};

#[derive(Debug, Clone)]
pub struct AirplaneService {
    handle: Airplane,
    data: AirplaneData,
}

impl Deref for AirplaneService {
    type Target = AirplaneData;

    fn deref(&self) -> &Self::Target {
        &self.data
    }
}

impl ReadOnlyService for AirplaneService {
    type UpdateEvent = AirplaneData;
    type Error = ();

    fn update(&mut self, event: Self::UpdateEvent) {
        self.data = event;
    }

    fn subscribe() -> Subscription<ServiceEvent<Self>> {
        Subscription::run_with(TypeId::of::<Self>(), |_| {
            channel(100, async |output| {
                super::pump_service(
                    "airplane mode service",
                    output,
                    Airplane::connect,
                    |handle: &Airplane| handle.updates().boxed(),
                    |handle: &Airplane| {
                        let handle = handle.clone();
                        let mut initialized = false;
                        move |data: AirplaneData| {
                            if initialized {
                                Some(ServiceEvent::Update(data))
                            } else {
                                initialized = true;
                                Some(ServiceEvent::Init(AirplaneService {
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

impl Service for AirplaneService {
    type Command = AirplaneCommand;

    fn command(&mut self, command: Self::Command) -> Task<ServiceEvent<Self>> {
        let handle = self.handle.clone();

        Task::future(async move {
            if let Err(err) = handle.execute(command).await {
                warn!("Airplane mode command failed: {err:#}");
            }
        })
        .discard()
    }
}

pub fn icon(active: bool) -> StaticIcon {
    if active {
        StaticIcon::AirplaneOn
    } else {
        StaticIcon::AirplaneOff
    }
}
