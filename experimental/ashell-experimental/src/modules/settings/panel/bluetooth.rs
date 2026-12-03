//! Bluetooth in the `settings` panel: its tile and its page.

use ashell_i18n::t;
use ashell_services::bluetooth::{BluetoothCommand, BluetoothDevice, BluetoothState};
use guido::prelude::*;
use styletto::Icon;
use styletto::components::list::{empty, row, scroll_list, section};
use styletto::components::tile;

use super::{Page, below_head, column, head, list_height, push, switch};
use crate::modules::settings::{Settings, items};

/// The icon turns it on or off, the rest opens its page. Under its name, the
/// devices connected, or whether it is on.
pub(super) fn tile(settings: Settings, stack: RwSignal<Vec<Page>>) -> Container {
    let data = settings.bluetooth.data;

    let active = create_memo(move || data.with(|data| data.state == BluetoothState::Active));
    let summary = bluetooth_summary(settings);

    container().width(fill()).child(
        tile::tile(Icon::Bluetooth, t!("settings-bluetooth"))
            .subtitle(move || summary.get())
            .active(active)
            .on_toggle(move |_| settings.bluetooth.commands.send(BluetoothCommand::Toggle))
            .on_open(move || push(stack, Page::Bluetooth)),
    )
}

/// The devices connected, or whether Bluetooth is on.
fn bluetooth_summary(settings: Settings) -> Memo<String> {
    let data = settings.bluetooth.data;

    create_memo(move || {
        data.with(|data| match data.state {
            BluetoothState::Active => {
                let connected: Vec<_> = data
                    .devices
                    .iter()
                    .filter(|d| d.connected)
                    .map(|d| d.name.as_str())
                    .collect();

                if connected.is_empty() {
                    t!("settings-on")
                } else {
                    connected.join(", ")
                }
            }
            _ => t!("settings-off"),
        })
    })
}

/// The devices: those known, a click connecting or disconnecting one, and
/// those found nearby, a click pairing one. Opening it with Bluetooth on, or
/// turning it on here, looks for devices.
pub(super) fn page(settings: Settings, stack: RwSignal<Vec<Page>>) -> Container {
    let data = settings.bluetooth.data;

    let active = create_memo(move || data.with(|data| data.state == BluetoothState::Active));
    let none = create_memo(move || data.with(|data| data.devices.is_empty()));
    let paired = move |paired: bool| {
        move || {
            data.with(|data| {
                data.devices
                    .iter()
                    .filter(|d| d.paired == paired)
                    .cloned()
                    .collect::<Vec<_>>()
            })
        }
    };
    let discovering = create_memo(move || data.with(|data| data.discovering));

    // Not again while a search runs: BlueZ turns the second one down.
    create_effect(move || {
        if active.get() && !data.with_untracked(|data| data.discovering) {
            settings
                .bluetooth
                .commands
                .send(BluetoothCommand::StartDiscovery);
        }
    });

    let header = head(
        stack,
        t!("settings-bluetooth"),
        bluetooth_summary(settings),
        switch(
            move || items::bluetooth_icon(active.get()),
            active,
            move || settings.bluetooth.commands.send(BluetoothCommand::Toggle),
        ),
    );

    column(below_head()).child(header).child(move || {
        if !active.get() {
            return empty(Icon::BluetoothOff, t!("settings-bluetooth-off")).into_any();
        }
        if none.get() && !discovering.get() {
            return empty(Icon::Bluetooth, t!("settings-bluetooth-no-devices")).into_any();
        }

        scroll_list(list_height())
            .child(section(t!("settings-bluetooth-known-devices")))
            .children(keyed(
                paired(true),
                |device| device.path.clone(),
                move |device| known_device(settings, device),
            ))
            .child(section(move || {
                if discovering.get() {
                    t!("settings-scanning")
                } else {
                    t!("settings-bluetooth-available")
                }
            }))
            .children(keyed(
                paired(false),
                |device| device.path.clone(),
                move |device| nearby_device(settings, device),
            ))
            .into_any()
    })
}

/// A paired device: a click connects or disconnects it.
fn known_device(settings: Settings, device: BluetoothDevice) -> impl Widget {
    let path = device.path.clone();
    let command = if device.connected {
        BluetoothCommand::DisconnectDevice(path)
    } else {
        BluetoothCommand::ConnectDevice(path)
    };
    let note = match (device.connected, device.battery) {
        (true, Some(level)) => format!("{} · {level}%", t!("settings-connected")),
        (true, None) => t!("settings-connected"),
        (false, _) => t!("settings-disconnected"),
    };

    row(device.name)
        .icon(Icon::Bluetooth)
        .subtitle(note)
        .selected(device.connected)
        .on_click(move || settings.bluetooth.commands.send(command.clone()))
}

/// A device found nearby: a click pairs it.
fn nearby_device(settings: Settings, device: BluetoothDevice) -> impl Widget {
    let path = device.path;

    row(device.name)
        .icon(Icon::Bluetooth)
        .subtitle(t!("settings-bluetooth-pair"))
        .on_click(move || {
            settings
                .bluetooth
                .commands
                .send(BluetoothCommand::PairDevice(path.clone()))
        })
}
