//! Wi-Fi in the `settings` panel: its tile, the networks nearby, joining
//! one, its password, and sharing the one in use.

use std::cell::Cell;
use std::cmp::Reverse;
use std::sync::Arc;

use ashell_i18n::t;
use ashell_services::network::{
    AccessPointData, ActiveConnectionInfo, Band, NetworkCommand, NetworkData, PasswordReply,
    PasswordRequest, PskOutcome, Redacted,
};
use guido::prelude::*;
use styletto::components::button::{Fill, Variant, button};
use styletto::components::input::password_field;
use styletto::components::list::{back, empty, page_header, row, scroll_list};
use styletto::components::tile;
use styletto::components::toggle::toggle;
use styletto::components::tooltip::tooltip;
use styletto::foundations::control::Size;
use styletto::foundations::icons::spinning;
use styletto::foundations::tokens::{icon as icon_box, radius, size};
use styletto::foundations::typography::{self as ty, Typeset};
use styletto::primitives::text::{PaletteColors, caption, label, typed};
use styletto::{Icon, centered_row, icon, look};

use super::{Page, below_head, column, head, list_height, mark, push, switch};
use crate::modules::PanelRequested;
use crate::modules::settings::{Settings, items, qr};
use crate::services::NetworkCall;

/// Who waits for the password page's answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Ask {
    /// The user, joining a secured network that has no saved profile.
    Join(AccessPointData),
    /// NetworkManager or iwd, for a network's passphrase.
    Daemon(PasswordRequest),
}

impl Ask {
    fn ssid(&self) -> &str {
        match self {
            Ask::Join(access_point) => &access_point.ssid,
            Ask::Daemon(request) => &request.ssid,
        }
    }
}

/// Wi-Fi as its tile and its page show it, made once for both.
#[derive(Clone, Copy)]
pub(super) struct Wifi {
    enabled: Memo<bool>,
    /// The network in use: its name and its signal.
    in_use: Memo<Option<(String, Icon)>>,
}

impl Wifi {
    pub(super) fn new(settings: Settings) -> Self {
        let network = settings.network.data;

        Self {
            enabled: create_memo(move || {
                network.with(|state| state.data.as_ref().is_some_and(|data| data.wifi_enabled))
            }),
            in_use: create_memo(move || {
                network.with(|state| {
                    state.data.as_ref().and_then(|data| {
                        data.active_connections
                            .iter()
                            .find_map(|connection| match connection {
                                ActiveConnectionInfo::WiFi { name, strength, .. } => {
                                    Some((name.clone(), items::wifi_icon(*strength)))
                                }
                                _ => None,
                            })
                    })
                })
            }),
        }
    }

    /// The signal of the network in use; with none, no arc while Wi-Fi is
    /// on, and a stroke through it while off.
    fn icon(self) -> Icon {
        self.in_use
            .with(|in_use| in_use.as_ref().map(|(_, icon)| *icon))
            .unwrap_or_else(|| items::idle_wifi_icon(self.enabled.get()))
    }

    /// The network in use, or whether Wi-Fi is on.
    fn summary(self) -> String {
        match self
            .in_use
            .with(|in_use| in_use.as_ref().map(|(name, _)| name.clone()))
        {
            Some(name) => name,
            None if self.enabled.get() => t!("settings-on"),
            None => t!("settings-off"),
        }
    }
}

/// The icon turns Wi-Fi on or off, the rest opens its page.
pub(super) fn tile(settings: Settings, wifi: Wifi, stack: RwSignal<Vec<Page>>) -> Container {
    container().width(fill()).child(
        tile::tile(move || wifi.icon(), t!("settings-wifi"))
            .subtitle(move || wifi.summary())
            .active(wifi.enabled)
            .on_toggle(move |_| settings.toggle_wifi())
            .on_open(move || {
                if wifi.enabled.get() {
                    settings.send_network(NetworkCommand::ScanNearByWiFi);
                }
                push(stack, Page::Wifi);
            }),
    )
}

/// What the Wi-Fi page shows under its head.
#[derive(Clone, Copy, PartialEq, Eq)]
enum WifiList {
    Off,
    Empty,
    Networks,
}

/// A network nearby, as its row shows it.
#[derive(Clone, PartialEq)]
struct Nearby {
    ssid: String,
    icon: Icon,
    band: Option<Band>,
    secured: bool,
    connected: bool,
    known: bool,
    /// Its password can be read, to share it: the network in use, on
    /// NetworkManager.
    shareable: bool,
}

/// The networks nearby: the one in use first, then those with a saved
/// profile, then the strongest.
fn nearby(data: &NetworkData) -> Vec<Nearby> {
    let mut networks: Vec<_> = data
        .wireless_access_points
        .iter()
        .map(|ap| (ap, data.is_known_ssid(&ap.ssid)))
        .collect();
    networks.sort_by_key(|(ap, known)| (!ap.working, !known, Reverse(ap.strength)));

    networks
        .into_iter()
        .map(|(ap, known)| Nearby {
            ssid: ap.ssid.clone(),
            icon: items::wifi_icon(ap.strength),
            band: Band::from_frequency(ap.frequency),
            secured: !ap.public,
            connected: ap.working,
            known,
            shareable: ap.working && data.can_read_psk(),
        })
        .collect()
}

/// The networks nearby, the one in use checked; a click on another joins
/// it. The icon at the head turns Wi-Fi on or off; opening the page with it
/// on, or turning it on here, scans.
pub(super) fn page(settings: Settings, wifi: Wifi, stack: RwSignal<Vec<Page>>) -> Container {
    let network = settings.network.data;
    let enabled = wifi.enabled;

    let networks = create_memo(move || {
        network.with(|state| state.data.as_ref().map(nearby).unwrap_or_default())
    });
    let scanning = create_memo(move || {
        network.with(|state| {
            state
                .data
                .as_ref()
                .is_some_and(|data| data.scanning_nearby_wifi)
        })
    });
    let shows = create_memo(move || {
        if !enabled.get() {
            WifiList::Off
        } else if networks.with(Vec::is_empty) && !scanning.get() {
            WifiList::Empty
        } else {
            WifiList::Networks
        }
    });

    // Turned on here; the tile scans as it opens the page, which is made
    // again on coming back to it.
    let was = Cell::new(None);
    create_effect(move || {
        let on = enabled.get();
        if on && was.replace(Some(on)) == Some(false) {
            settings.send_network(NetworkCommand::ScanNearByWiFi);
        }
    });

    let header = head(
        stack,
        t!("settings-wifi"),
        move || wifi.summary(),
        switch(
            move || {
                if enabled.get() {
                    Icon::Wifi
                } else {
                    Icon::WifiOff
                }
            },
            enabled,
            move || settings.toggle_wifi(),
        ),
    );

    column(below_head())
        .child(header)
        .child(move || match shows.get() {
            WifiList::Off => empty(Icon::WifiOff, t!("settings-wifi-off")).into_any(),
            WifiList::Empty => empty(Icon::Wifi, t!("settings-wifi-no-networks")).into_any(),
            WifiList::Networks => column(size::S2.px())
                .child(scroll_list(list_height()).children(keyed(
                    move || networks.get(),
                    |network| network.ssid.clone(),
                    move |network| nearby_row(settings, stack, network),
                )))
                .child(wifi_footer(settings, networks, scanning))
                .into_any(),
        })
}

/// A network nearby: its signal, a lock when secured and its band; a click
/// on one not in use joins it, and the one in use can be shared.
fn nearby_row(settings: Settings, stack: RwSignal<Vec<Page>>, network: Nearby) -> impl Widget {
    let note = if network.connected {
        t!("settings-connected")
    } else if network.known {
        t!("settings-wifi-saved")
    } else if network.secured {
        t!("settings-wifi-secured")
    } else {
        t!("settings-wifi-open")
    };
    let share = network.shareable.then(|| {
        let ssid = network.ssid.clone();

        tooltip(t!("settings-wifi-share")).child(
            button()
                .icon(Icon::QrCode)
                .size(Size::Sm)
                .fill(Fill::Ghost)
                .on_click(move || push(stack, Page::Share(ssid.clone()))),
        )
    });
    let join = (!network.connected).then(|| {
        let network = network.clone();

        Callback::new(move || join(settings, stack, &network))
    });

    let trailing = container()
        .layout(centered_row(size::S2.px()))
        .child(share)
        .child(
            network
                .secured
                .then(|| icon(Icon::Lock, icon_box::SMALL.px(), look().color(|c| c.dim))),
        )
        .child(network.band.map(|band| {
            typed(band_name(band), ty::LABEL_XSMALL)
                .color(look().eased(|c| c.sub))
                .nowrap()
        }));

    row(network.ssid)
        .icon(network.icon)
        .subtitle(note)
        .checked(network.connected)
        .trailing(trailing)
        .on_click(join)
}

fn band_name(band: Band) -> String {
    match band {
        Band::TwoPointFourGhz => "2.4 GHz",
        Band::FiveGhz => "5 GHz",
        Band::SixGhz => "6 GHz",
        Band::SixtyGhz => "60 GHz",
    }
    .to_owned()
}

/// The access point of `ssid` in the last snapshot.
fn access_point(settings: Settings, ssid: &str) -> Option<AccessPointData> {
    settings.network.data.with_untracked(|state| {
        state.data.as_ref().and_then(|data| {
            data.wireless_access_points
                .iter()
                .find(|ap| ap.ssid == ssid)
                .cloned()
        })
    })
}

/// As ashell's: asks first before joining an open network, joins a saved
/// one at once, and asks the password of a secured one. The page keeps the
/// access point, should a scan lose it meanwhile.
fn join(settings: Settings, stack: RwSignal<Vec<Page>>, network: &Nearby) {
    let Some(access_point) = access_point(settings, &network.ssid) else {
        return;
    };

    if !network.secured {
        push(stack, Page::OpenNetwork(access_point));
    } else if network.known {
        connect(settings, access_point, None, false);
    } else {
        push(stack, Page::Password(Ask::Join(access_point)));
    }
}

/// Joins `access_point`, as the last snapshot has it if it still does.
fn connect(
    settings: Settings,
    access_point: AccessPointData,
    password: Option<Redacted<String>>,
    connect_once: bool,
) {
    let access_point = self::access_point(settings, &access_point.ssid).unwrap_or(access_point);

    settings.send_network(NetworkCommand::SelectAccessPoint {
        access_point,
        password,
        connect_once,
    });
}

/// Before joining an open network, as ashell's: what is sent on it may be
/// seen by others. Where the backend can, it joins only this time, leaving
/// no profile behind.
pub(super) fn open_network(
    settings: Settings,
    access_point: AccessPointData,
    stack: RwSignal<Vec<Page>>,
) -> Container {
    let network = settings.network.data;
    let ssid = access_point.ssid.clone();

    let once = create_signal(false);
    let can_once = {
        let ssid = ssid.clone();

        create_memo(move || {
            network.with(|state| {
                state
                    .data
                    .as_ref()
                    .is_some_and(|data| data.can_connect_once(&ssid))
            })
        })
    };
    let confirm = move || {
        let once = once.get_untracked() && can_once.into_signal().get_untracked();

        connect(settings, access_point.clone(), None, once);
        back(stack)();
    };
    let warning = t!("settings-wifi-open-network-warning", ssid = ssid.clone());

    let header = head(
        stack,
        ssid,
        t!("settings-wifi-open-network"),
        mark(Icon::Wifi),
    );
    let note = container()
        .width(fill())
        .padding([0.0, size::S3.px()])
        .child(typed(warning, ty::LABEL_MEDIUM).color(look().eased(|c| c.sub)));

    column(below_head())
        .child(header)
        .child(note)
        .child(move || {
            can_once.get().then(|| {
                row(t!("settings-wifi-connect-once"))
                    .trailing(toggle(once).on_toggle(move |on| once.set(on)))
            })
        })
        .child(confirm_row(back(stack), confirm, true))
}

/// Cancel, and Connect while `enabled`, at the end of a page.
fn confirm_row<M>(
    cancel: impl Fn() + 'static,
    connect: impl Fn() + 'static,
    enabled: impl IntoSignal<bool, M>,
) -> Container {
    container()
        .width(fill())
        .layout(centered_row(size::S2.px()).main_alignment(MainAlignment::End))
        .child(
            button()
                .label(t!("settings-cancel"))
                .fill(Fill::Ghost)
                .on_click(cancel),
        )
        .child(
            button()
                .label(t!("settings-wifi-connect"))
                .variant(Variant::Accent)
                .enabled(enabled)
                .on_click(connect),
        )
}

/// How many networks there are, and a button that scans again, busy while
/// a scan runs.
fn wifi_footer(settings: Settings, networks: Memo<Vec<Nearby>>, scanning: Memo<bool>) -> Container {
    let count = create_memo(move || networks.with(Vec::len));

    container()
        .width(fill())
        .padding([0.0, size::S3.px()])
        .layout(centered_row(size::S2.px()))
        .child(container().width(fill()).child(caption(move || {
            t!("settings-wifi-count", count = count.get())
        })))
        .child(
            button()
                .icon(Icon::Refresh)
                .size(Size::Sm)
                .fill(Fill::Ghost)
                .busy(scanning)
                .on_click(move || settings.send_network(NetworkCommand::ScanNearByWiFi)),
        )
}

/// Turns while the password is read, as large as a small button.
fn spinner() -> Container {
    container()
        .width(Size::Sm.height())
        .height(Size::Sm.height())
        .layout(Flex::column().center())
        .child(
            spinning(Icon::Refresh)
                .size(icon_box::SMALL)
                .color(look().color(|c| c.accent.text)),
        )
}

/// The share page once the password is read: its QR code, and the password
/// to type by hand, or why there is none.
#[derive(Clone, PartialEq)]
struct Shared {
    qr: Option<Arc<[u8]>>,
    password: Option<String>,
    note: Option<String>,
}

impl Shared {
    /// As ashell's share dialog: `outcome` is `None` when reading failed.
    fn new(ssid: &str, outcome: Option<&PskOutcome>) -> Self {
        let qr = outcome
            .and_then(|outcome| outcome.wifi_uri(ssid))
            .and_then(|uri| qr::svg(&uri))
            .map(|svg| Arc::from(svg.into_bytes()));
        let (password, note) = match outcome {
            Some(PskOutcome::Password { psk, .. }) => (Some(psk.as_inner().clone()), None),
            Some(PskOutcome::Open { .. }) => (None, Some(t!("settings-wifi-share-open"))),
            Some(PskOutcome::PasswordUnavailable) => {
                (None, Some(t!("settings-wifi-share-unavailable")))
            }
            Some(PskOutcome::Unsupported) => (None, Some(t!("settings-wifi-share-unsupported"))),
            None => (None, Some(t!("settings-wifi-share-error"))),
        };

        Self { qr, password, note }
    }
}

/// The network in use as a QR code a phone scans to join it, and its
/// password to type by hand, as ashell shares it. The password is read when
/// the page opens and kept only while it shows.
pub(super) fn share(settings: Settings, ssid: String, stack: RwSignal<Vec<Page>>) -> Container {
    let outcome = create_signal(None::<Option<PskOutcome>>);
    let writer = outcome.writer();
    let (answer, read) = futures::channel::oneshot::channel();
    let shared = {
        let ssid = ssid.clone();

        create_memo(move || {
            outcome.with(|outcome| {
                outcome
                    .as_ref()
                    .map(|outcome| Shared::new(&ssid, outcome.as_ref()))
            })
        })
    };
    let hint = t!("settings-wifi-share-hint", ssid = ssid.clone());

    settings
        .network
        .commands
        .send(NetworkCall::ReadPsk(ssid.clone(), answer));
    create_task(move |_| async move {
        writer.set_always(Some(read.await.ok().flatten()));
    });

    let header = head(
        stack,
        t!("settings-wifi-share-title"),
        ssid,
        mark(Icon::Wifi),
    );

    column(below_head())
        .child(header)
        .child(move || match shared.get() {
            None => container()
                .width(fill())
                .layout(Flex::column().center())
                .child(spinner())
                .into_any(),
            Some(shared) => shared_view(shared, hint.clone()).into_any(),
        })
}

/// The code on its light ground, the hint under it, then the password or
/// the note.
fn shared_view(shared: Shared, hint: String) -> Container {
    let side = size::scaled(200.0);
    let words = |text: String| {
        typed(text, ty::LABEL_MEDIUM)
            .color(look().eased(|c| c.sub))
            .align(TextAlign::Center)
    };

    let hint = shared.qr.is_some().then(|| words(hint));

    container()
        .width(fill())
        .layout(
            Flex::column()
                .spacing(size::S3.px())
                .cross_alignment(CrossAlignment::Center),
        )
        .child(shared.qr.map(|svg| {
            container()
                .padding(size::S2.px())
                .corners(radius::MEDIUM.corners())
                .background(Color::WHITE)
                .child(
                    container()
                        .width(side)
                        .height(side)
                        .child(image(ImageSource::SvgBytes(svg))),
                )
        }))
        .child(hint)
        .child(shared.password.map(|password| {
            container()
                .layout(centered_row(size::S2.px()))
                .child(caption(t!("settings-wifi-share-password")))
                .child(label(password))
        }))
        .child(shared.note.map(words))
}

/// A network's password, for the user joining it or for its daemon asking.
/// Enter or Connect answers with what is typed, once something is; back or
/// Cancel gives up, telling a daemon the user dismissed it. The password is
/// the field's until it is sent, wiped with the page.
pub(super) fn password(settings: Settings, ask: Ask, stack: RwSignal<Vec<Page>>) -> Container {
    let password = create_password();
    let revealed = create_signal(false);
    let typed_any = create_memo(move || !password.is_empty());
    let requested = expect_context::<PanelRequested>().0.get_untracked();
    let connect = {
        let ask = ask.clone();

        move || {
            if password.with_untracked(|secret| secret.is_empty()) {
                return;
            }
            let secret = password.take();

            answer(
                settings,
                stack,
                &ask,
                Some(Redacted::new(secret.expose().to_owned())),
            );
        }
    };
    let cancel = {
        let ask = ask.clone();

        move || answer(settings, stack, &ask, None)
    };

    let header = page_header(ask.ssid().to_owned())
        .subtitle(t!("settings-wifi-password-required"))
        .on_back(cancel.clone())
        .trailing(mark(Icon::Wifi));
    let reveal = button()
        .icon(move || {
            Some(if revealed.get() {
                Icon::EyeOff
            } else {
                Icon::Eye
            })
        })
        .size(Size::Sm)
        .fill(Fill::Ghost)
        .on_click(move || revealed.update(|revealed| *revealed = !*revealed));
    let field = password_field()
        .on_submit(connect.clone())
        .extra(reveal)
        .child(icon(
            Icon::Lock,
            icon_box::SMALL.px(),
            look().color(|c| c.sub),
        ))
        .child(container().width(fill()).child({
            let input = password_input(password)
                .typeset(ty::LABEL_MEDIUM)
                .palette_colors()
                .placeholder(t!("settings-wifi-password"))
                .reveal(revealed)
                .on_submit(connect.clone());

            // Opened by itself, the panel waits for a click: what the user
            // types elsewhere must not become the password.
            if requested { input } else { input.autofocus() }
        }));

    column(below_head())
        .child(header)
        .child(field)
        .child(confirm_row(cancel, connect, typed_any))
}

/// Answers `ask`: joins its network with `password`, or tells its daemon
/// the user gave up.
fn answer(
    settings: Settings,
    stack: RwSignal<Vec<Page>>,
    ask: &Ask,
    password: Option<Redacted<String>>,
) {
    match ask {
        Ask::Daemon(request) => {
            let reply = password.map_or(PasswordReply::Cancel, PasswordReply::Password);

            settings.reply_password(request.id, reply);
        }
        Ask::Join(access_point) => {
            if password.is_some() {
                connect(settings, access_point.clone(), password, false);
            }
            back(stack)();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_network_in_use_comes_first_then_those_known_then_the_strongest() {
        let mut data = crate::modules::settings::sample::network().data.unwrap();
        data.wireless_access_points.reverse();

        let order: Vec<_> = nearby(&data).into_iter().map(|n| n.ssid).collect();

        assert_eq!(order, ["Home", "Neighbours", "Café"]);
    }
}
