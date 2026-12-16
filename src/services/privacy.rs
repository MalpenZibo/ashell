use super::{ReadOnlyService, ServiceEvent};
use ashell_services::privacy::Privacy;
use iced::{Subscription, futures::StreamExt, stream::channel};
use std::{any::TypeId, ops::Deref};

pub use ashell_services::privacy::PrivacyData;

#[derive(Debug, Clone)]
pub struct PrivacyService {
    data: PrivacyData,
}

impl Deref for PrivacyService {
    type Target = PrivacyData;

    fn deref(&self) -> &Self::Target {
        &self.data
    }
}

impl ReadOnlyService for PrivacyService {
    type UpdateEvent = PrivacyData;
    type Error = ();

    fn update(&mut self, event: Self::UpdateEvent) {
        self.data = event;
    }

    fn subscribe() -> Subscription<ServiceEvent<Self>> {
        Subscription::run_with(TypeId::of::<Self>(), |_| {
            channel(100, async |output| {
                super::pump_service(
                    "privacy service",
                    output,
                    Privacy::connect,
                    |handle: &Privacy| handle.updates().boxed(),
                    |_handle: &Privacy| {
                        let mut initialized = false;
                        move |data: PrivacyData| {
                            if initialized {
                                Some(ServiceEvent::Update(data))
                            } else {
                                initialized = true;
                                Some(ServiceEvent::Init(PrivacyService { data }))
                            }
                        }
                    },
                )
                .await;
            })
        })
    }
}
