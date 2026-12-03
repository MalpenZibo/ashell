//! The `settings` panel, as the prototype's: the battery and the power
//! buttons, the levels, the toggles, and the batteries of other devices; and
//! the pages they open: power, the outputs, the inputs, the power profiles,
//! Bluetooth, Wi-Fi and the VPNs, each page in a module of its own.

mod bluetooth;
mod levels;
mod power;
mod power_profile;
mod vpn;
mod wifi;

use ashell_i18n::t;
use ashell_services::bluetooth::BluetoothState;
use ashell_services::network::{AccessPointData, NetworkData};
use ashell_services::upower::PowerProfile;
use guido::prelude::*;
use styletto::components::button::button;
use styletto::components::level::level_indicator;
use styletto::components::list::{back, page_header, pages};
use styletto::components::tag::tag;
use styletto::components::tile::{small_tile, tile};
use styletto::foundations::control::Size;
use styletto::foundations::tokens::size;
use styletto::foundations::typography as ty;
use styletto::primitives::text::typed;
use styletto::{Icon, icon, look};

use super::{Settings, Sound, items};
use crate::modules::configurator::Shown;
use crate::modules::{ClosePanel, Modules, PanelRequested};
use power::{battery, power_commands, run};
use wifi::{Ask, Wifi};

/// As the prototype's, following the density.
pub fn width() -> f32 {
    size::scaled(392.0)
}

/// How tall a page's list grows before it scrolls, following the density.
fn list_height() -> f32 {
    size::scaled(320.0)
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Page {
    Main,
    Power,
    Devices(Sound),
    PowerProfiles,
    Bluetooth,
    Wifi,
    Password(Ask),
    OpenNetwork(AccessPointData),
    Share(String),
    Vpn,
}

pub fn view(settings: Settings) -> Container {
    let stack = create_signal(vec![Page::Main]);
    let wifi = Wifi::new(settings);

    follow_password_requests(settings, stack);

    // At its own height while the panel grows to it: laid out at the growing
    // height, a page's list would shrink and show its scrollbar.
    container()
        .width(width())
        .height(natural())
        .padding(size::S4.px())
        .child(pages(stack, move |page| match page {
            Page::Main => main(settings, wifi, stack),
            Page::Power => power::page(settings, stack),
            Page::Devices(sound) => levels::devices(settings, sound, stack),
            Page::PowerProfiles => power_profile::page(settings, stack),
            Page::Bluetooth => bluetooth::page(settings, stack),
            Page::Wifi => wifi::page(settings, wifi, stack),
            Page::Password(ask) => wifi::password(settings, ask, stack),
            Page::OpenNetwork(access_point) => wifi::open_network(settings, access_point, stack),
            Page::Share(ssid) => wifi::share(settings, ssid, stack),
            Page::Vpn => vpn::page(settings, stack),
        }))
}

/// While the panel is open, the oldest password request a daemon waits for
/// has its page on top, and one no longer pending leaves. A panel that opened
/// for the requests closes with them, its pages as they are.
fn follow_password_requests(settings: Settings, stack: RwSignal<Vec<Page>>) {
    let requests = settings.passwords.waiting;
    let requested = expect_context::<PanelRequested>().0;

    create_effect(move || {
        requests.with(|requests| {
            let stale = |page: &Page| {
                !requested.get_untracked()
                    && matches!(page, Page::Password(Ask::Daemon(request)) if !requests.contains(request))
            };
            let oldest = requests
                .first()
                .map(|request| Page::Password(Ask::Daemon(request.clone())));
            let (any_stale, shown) = stack.with_untracked(|pages| {
                (
                    pages.iter().any(stale),
                    oldest.as_ref().is_none_or(|oldest| pages.contains(oldest)),
                )
            });

            if any_stale || !shown {
                stack.update(|pages| {
                    pages.retain(|page| !stale(page));
                    pages.extend(oldest.filter(|_| !shown));
                });
            }
        })
    });
}

/// Between the main page's groups.
fn sections() -> f32 {
    size::S6.px()
}

/// Between a page's head and its list, whose rows are padded already: as far
/// apart as the main page's groups look.
fn below_head() -> f32 {
    size::S4.px()
}

fn main(settings: Settings, wifi: Wifi, stack: RwSignal<Vec<Page>>) -> Container {
    let upower = settings.upower.data;

    let any_peripheral = create_memo(move || upower.with(|data| !data.peripherals.is_empty()));

    column(sections())
        .child(header(settings, stack))
        .child(levels::view(settings, stack))
        .child(tiles(settings, wifi, stack))
        .child(move || any_peripheral.get().then(|| peripherals(settings)))
}

fn push(stack: RwSignal<Vec<Page>>, page: Page) {
    stack.update(|pages| pages.push(page));
}

/// A page's head: back, the title with what stands now under it, and at the
/// end the feature's icon: a switch when the page can turn it on and off, a
/// mark when it cannot.
fn head<M>(
    stack: RwSignal<Vec<Page>>,
    title: String,
    status: impl IntoSignal<String, M>,
    end: impl Widget + 'static,
) -> impl Widget {
    page_header(title)
        .subtitle(status)
        .on_back(back(stack))
        .trailing(end)
}

/// The feature's icon at a page's head, when nothing there turns it on or
/// off: bare, where a switch's icon would be.
fn mark<M>(kind: impl IntoSignal<Icon, M>) -> Container {
    container()
        .width(Size::Lg.height())
        .layout(Flex::column().center())
        .child(icon(kind, Size::Lg.icon(), look().color(|c| c.sub)))
}

/// The feature's icon at a page's head as a switch, filled while on.
fn switch<M>(
    kind: impl IntoSignal<Icon, M>,
    on: Memo<bool>,
    flip: impl Fn() + 'static,
) -> impl Widget {
    let kind = kind.into_signal();

    button()
        .icon(move || Some(kind.get()))
        .size(Size::Lg)
        .active(on)
        .on_click(flip)
}

fn column(spacing: f32) -> Container {
    container()
        .width(fill())
        .layout(Flex::column().spacing(spacing))
}

/// The battery, then the button to the config window, the lock button and
/// the one to the power page.
fn header(settings: Settings, stack: RwSignal<Vec<Page>>) -> Container {
    let close = expect_context::<ClosePanel>();
    let modules = expect_context::<Modules>();
    let lock = create_memo(move || settings.config.with(|c| c.lock.clone()));
    // Worth a page with more than the lock, which has its own button here.
    let has_power = create_memo(move || {
        settings
            .config
            .with(|c| power_commands(c).len() > usize::from(c.lock.is_some()))
    });

    container()
        .width(fill())
        .layout(styletto::centered_row(size::S2.px()))
        .child(
            container()
                .width(fill())
                .layout(Flex::row())
                .child(battery(settings)),
        )
        .child({
            let close = close.clone();

            button().icon(Icon::Settings).on_click(move || {
                close.close();
                modules.configure(Shown::Settings);
            })
        })
        .child(move || {
            lock.get().map(|lock| {
                let close = close.clone();

                button()
                    .icon(Icon::Lock)
                    .on_click(move || run(&lock, &close))
            })
        })
        .child(move || {
            has_power.get().then(|| {
                button()
                    .icon(Icon::Power)
                    .on_click(move || push(stack, Page::Power))
            })
        })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Tile {
    Wifi,
    Bluetooth,
    Vpn,
    Airplane,
    PowerProfile,
    IdleInhibitor,
}

/// Wi-Fi, Bluetooth, the VPNs, airplane mode, the power profile and the idle
/// inhibitor, two to a row, each as ashell has it: Wi-Fi with a Wi-Fi
/// device, the VPNs with a VPN profile, airplane mode while it can be
/// changed, the others while their service is there. As ashell's, one
/// missing leaves no gap: the next takes its place.
fn tiles(settings: Settings, wifi: Wifi, stack: RwSignal<Vec<Page>>) -> Container {
    let network = settings.network.data;
    let bluetooth = settings.bluetooth.data;
    let upower = settings.upower.data;
    let inhibited = settings.idle.inhibited;

    let present = create_memo(move || {
        let network = |has: fn(&NetworkData) -> bool| {
            network.with(|state| state.data.as_ref().is_some_and(has))
        };

        [
            network(|data| data.wifi_present).then_some(Tile::Wifi),
            bluetooth
                .with(|data| data.state != BluetoothState::Unavailable)
                .then_some(Tile::Bluetooth),
            network(|data| vpn::vpns(data).next().is_some()).then_some(Tile::Vpn),
            settings.airplane_changes().then_some(Tile::Airplane),
            upower
                .with(|data| data.power_profile != PowerProfile::Unknown)
                .then_some(Tile::PowerProfile),
            inhibited.get().is_some().then_some(Tile::IdleInhibitor),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
    });

    let view = move |tile| match tile {
        Tile::Wifi => wifi::tile(settings, wifi, stack),
        Tile::Bluetooth => bluetooth::tile(settings, stack),
        Tile::Vpn => vpn::tile(settings, stack),
        Tile::Airplane => airplane_tile(settings),
        Tile::PowerProfile => power_profile::tile(settings, stack),
        Tile::IdleInhibitor => idle_inhibitor(settings),
    };

    container().width(fill()).child(move || {
        column(size::S2.px()).children(
            present
                .get()
                .chunks(2)
                .map(|row| split(row.iter().map(|&tile| view(tile))))
                .collect::<Vec<_>>(),
        )
    })
}

/// `parts` side by side in two equal shares, the second left empty when
/// there is one.
fn split(parts: impl IntoIterator<Item = Container>) -> Container {
    let mut parts: Vec<_> = parts.into_iter().collect();
    if parts.len() == 1 {
        parts.push(container().width(fill()));
    }

    container()
        .width(fill())
        .layout(Flex::row().spacing(size::S2.px()))
        .children(parts)
}

fn idle_inhibitor(settings: Settings) -> Container {
    let inhibited = settings.idle.inhibited;

    // A small tile: half its share of the row.
    split([container().width(fill()).child(
        small_tile(Icon::Coffee)
            .active(move || inhibited.get() == Some(true))
            .on_toggle(move |_| settings.idle.toggle.send(())),
    )])
}

fn airplane_tile(settings: Settings) -> Container {
    let on = create_memo(move || settings.airplane_on());

    container().width(fill()).child(
        tile(Icon::Plane, t!("settings-airplane"))
            .active(on)
            .on_toggle(move |_| settings.toggle_airplane()),
    )
}

/// A chip for each device that reports a battery: its name and how full.
fn peripherals(settings: Settings) -> Container {
    let upower = settings.upower.data;

    let devices = create_memo(move || upower.with(|data| data.peripherals.clone()));

    container()
        .width(fill())
        .layout(Flex::row().spacing(size::S2.px()).wrap(true))
        .children(keyed(
            move || devices.get(),
            |device| device.path.clone(),
            |device| {
                tag()
                    .size(Size::Sm)
                    .child(
                        level_indicator(
                            items::peripheral_levels(device.kind),
                            device.data.capacity as f32,
                        )
                        .level(items::battery_level(
                            &device.data,
                            items::THRESHOLDS,
                            false,
                        )),
                    )
                    .child(
                        typed(
                            format!("{} · {}%", device.name, device.data.capacity),
                            ty::LABEL_XSMALL,
                        )
                        .color(look().eased(|c| c.sub))
                        .nowrap(),
                    )
            },
        ))
}
