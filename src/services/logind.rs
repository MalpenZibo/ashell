use super::{ReadOnlyService, ServiceEvent};
use ashell_services::logind::{Logind, ResumeEvent};
use iced::{
    Subscription,
    futures::{SinkExt, StreamExt},
    stream::channel,
};
use std::{any::TypeId, pin::pin};

#[derive(Debug, Clone)]
pub struct LogindService;

impl ReadOnlyService for LogindService {
    type UpdateEvent = ResumeEvent;
    type Error = String;

    fn update(&mut self, _event: Self::UpdateEvent) {}

    fn subscribe() -> Subscription<ServiceEvent<Self>> {
        Subscription::run_with(TypeId::of::<Self>(), |_| {
            channel(100, async move |mut output| {
                // Unlike the other services there is no first item to start
                // from: `Init` precedes any resume, so this pump cannot use
                // `pump_service` and retries by hand. The `Error` event is
                // sent only for the first failure of a streak.
                let mut failing = false;
                loop {
                    let handle = match Logind::connect().await {
                        Ok(handle) => {
                            failing = false;
                            handle
                        }
                        Err(e) => {
                            if !failing {
                                failing = true;
                                let err = format!("Failed to connect to system bus: {e}");
                                if output.send(ServiceEvent::Error(err)).await.is_err() {
                                    return;
                                }
                            }
                            tokio::time::sleep(super::SERVICE_RETRY_DELAY).await;
                            continue;
                        }
                    };

                    if output
                        .send(ServiceEvent::Init(LogindService))
                        .await
                        .is_err()
                    {
                        return;
                    }

                    let mut resumes = pin!(handle.resumes());
                    while let Some(event) = resumes.next().await {
                        if output.send(ServiceEvent::Update(event)).await.is_err() {
                            return;
                        }
                    }

                    tokio::time::sleep(super::SERVICE_RETRY_DELAY).await;
                }
            })
        })
    }
}
