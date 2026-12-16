use ashell_services::notifications::Notifications;
use iced::{
    Subscription,
    futures::{SinkExt, StreamExt},
    stream::channel,
};
use log::{debug, error};
use std::{
    hash::{Hash, Hasher},
    pin::pin,
    sync::Arc,
};

pub use ashell_services::notifications::{
    DEFAULT_ACTION_KEY, Notification, NotificationIcon, NotificationsCommand, NotificationsConfig,
    NotificationsData, Urgency,
};

/// The daemon's handle once it runs, then each snapshot, the first included.
#[derive(Debug, Clone)]
pub enum Event {
    Connected(Notifications),
    Snapshot(NotificationsData),
}

/// The configuration the daemon starts with. It is not part of the
/// subscription's identity: a new one must not restart the daemon, and
/// reaches it as `Configure` instead.
struct Start(Arc<NotificationsConfig>);

impl Hash for Start {
    fn hash<H: Hasher>(&self, _state: &mut H) {}
}

pub fn subscribe(config: Arc<NotificationsConfig>) -> Subscription<Event> {
    Subscription::run_with(Start(config), |Start(config)| {
        let config = NotificationsConfig::clone(config);
        channel(100, async move |mut output| {
            // `Connected` precedes the first snapshot and this event type is
            // not a `ServiceEvent`, so this pump retries by hand instead of
            // using `pump_service`.
            let mut failing = false;
            loop {
                let handle = match Notifications::connect(config.clone()).await {
                    Ok(handle) => {
                        failing = false;
                        handle
                    }
                    Err(err) => {
                        if std::mem::replace(&mut failing, true) {
                            debug!("Failed to initialize notifications service: {err}");
                        } else {
                            error!("Failed to initialize notifications service: {err}");
                        }
                        tokio::time::sleep(super::SERVICE_RETRY_DELAY).await;
                        continue;
                    }
                };

                let mut updates = pin!(handle.updates());
                if output.send(Event::Connected(handle.clone())).await.is_err() {
                    return;
                }

                while let Some(data) = updates.next().await {
                    if output.send(Event::Snapshot(data)).await.is_err() {
                        return;
                    }
                }

                tokio::time::sleep(super::SERVICE_RETRY_DELAY).await;
            }
        })
    })
}
