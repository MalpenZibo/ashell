use super::{ReadOnlyService, ServiceEvent};
use ashell_services::keyboard_locks::KeyboardLocks;
use iced::{Subscription, futures::StreamExt, stream::channel};
use std::{any::TypeId, ops::Deref};

pub use ashell_services::keyboard_locks::KeyboardLocksData;

#[derive(Debug, Clone)]
pub struct KeyboardLocksService {
    data: KeyboardLocksData,
}

impl Deref for KeyboardLocksService {
    type Target = KeyboardLocksData;

    fn deref(&self) -> &Self::Target {
        &self.data
    }
}

impl ReadOnlyService for KeyboardLocksService {
    type UpdateEvent = KeyboardLocksData;
    type Error = ();

    fn update(&mut self, event: Self::UpdateEvent) {
        self.data = event;
    }

    fn subscribe() -> Subscription<ServiceEvent<Self>> {
        Subscription::run_with(TypeId::of::<Self>(), |_| {
            channel(16, async |output| {
                super::pump_service(
                    "keyboard locks service",
                    output,
                    KeyboardLocks::connect,
                    |handle: &KeyboardLocks| handle.updates().boxed(),
                    |_handle: &KeyboardLocks| {
                        let mut initialized = false;
                        move |data: KeyboardLocksData| {
                            if initialized {
                                Some(ServiceEvent::Update(data))
                            } else {
                                initialized = true;
                                Some(ServiceEvent::Init(KeyboardLocksService { data }))
                            }
                        }
                    },
                )
                .await;
            })
        })
    }
}
