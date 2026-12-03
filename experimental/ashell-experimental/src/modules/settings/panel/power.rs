//! The battery and the power buttons in the `settings` panel, and the power
//! page.

use ashell_i18n::t;
use ashell_services::upower::{BatteryData, BatteryStatus, UPowerData};
use guido::prelude::*;
use styletto::Icon;
use styletto::components::level::{Level, Levels, level_indicator};
use styletto::components::list::{row, scroll_list, separator};
use styletto::components::tag::{Tone, tag};
use styletto::foundations::control::Size;
use styletto::primitives::text::caption;

use super::{Page, below_head, column, head, list_height, mark};
use crate::command;
use crate::modules::ClosePanel;
use crate::modules::settings::{Settings, SettingsConfig, items};

/// Runs a power button's `command`, the panel closing behind it.
pub(super) fn run(command: &str, close: &ClosePanel) {
    command::run(command.to_string());
    close.close();
}

/// The battery as the panel shows it.
#[derive(Clone, PartialEq)]
struct Battery {
    capacity: i64,
    level: Level,
    plugged: bool,
    note: String,
}

/// The battery, changing only with what the panel shows of it.
fn battery_state(settings: Settings) -> Memo<Option<Battery>> {
    let upower = settings.upower.data;

    create_memo(move || {
        upower.with(|data| {
            data.system_battery.map(|battery| Battery {
                capacity: battery.capacity,
                level: items::battery_level(
                    &battery,
                    items::THRESHOLDS,
                    items::held(data, &battery),
                ),
                plugged: items::plugged(data),
                note: charge_note(data, &battery),
            })
        })
    })
}

/// One of the battery's fields, its default while there is none.
fn field<T: Default + 'static>(
    state: Memo<Option<Battery>>,
    read: fn(&Battery) -> T,
) -> impl Fn() -> T + Copy + 'static {
    move || state.with(|battery| battery.as_ref().map(read).unwrap_or_default())
}

/// How full the battery is, and how long until full or empty.
pub(super) fn battery(settings: Settings) -> Container {
    let state = battery_state(settings);
    let present = create_memo(move || state.with(Option::is_some));
    let plugged = field(state, |b| b.plugged);

    container().child(move || {
        present.get().then(|| {
            tag()
                .size(Size::Md)
                .child(
                    level_indicator(Levels::BATTERY, field(state, |b| b.capacity as f32))
                        .level(field(state, |b| b.level))
                        .icon(move || plugged().then_some(Icon::BatteryCharging))
                        .percent(true)
                        .size(Size::Md),
                )
                .child(caption(field(state, |b| b.note.clone())))
        })
    })
}

/// How full the battery is and what it is doing, for the power page's head.
fn battery_status(settings: Settings) -> Memo<String> {
    let state = battery_state(settings);

    create_memo(move || {
        state.with(|battery| match battery {
            Some(b) if b.note.is_empty() => format!("{}%", b.capacity),
            Some(b) => format!("{}% · {}", b.capacity, b.note),
            None => String::new(),
        })
    })
}

/// What the battery is doing, as ashell says it, with the item's time left.
fn charge_note(data: &UPowerData, battery: &BatteryData) -> String {
    let plugged = items::plugged(data);

    match (battery.status, items::time_left(data)) {
        (BatteryStatus::Charging(_), Some(left)) => {
            t!("settings-power-full-in", duration = items::span(left))
        }
        (BatteryStatus::Charging(_), None) => t!("settings-power-status-charging"),
        _ if matches!(battery.status, BatteryStatus::Full)
            || plugged && battery.capacity >= 100 =>
        {
            t!("settings-power-status-full")
        }
        _ if plugged => t!("settings-power-status-not-charging"),
        (_, Some(left)) => t!("settings-power-empty-in", duration = items::span(left)),
        _ => String::new(),
    }
}

/// A power button: one that ends the session comes after the others.
pub(super) struct PowerButton {
    icon: Icon,
    label: String,
    command: String,
    ends: bool,
}

/// The power buttons that have a command, in the prototype's order.
pub(super) fn power_commands(config: &SettingsConfig) -> Vec<PowerButton> {
    [
        (Icon::Lock, t!("settings-power-lock"), &config.lock, false),
        (
            Icon::Moon,
            t!("settings-power-suspend"),
            &config.suspend,
            false,
        ),
        (
            Icon::HardDrive,
            t!("settings-power-hibernate"),
            &config.hibernate,
            false,
        ),
        (
            Icon::LogOut,
            t!("settings-power-logout"),
            &config.logout,
            false,
        ),
        (
            Icon::Refresh,
            t!("settings-power-reboot"),
            &config.reboot,
            true,
        ),
        (
            Icon::Power,
            t!("settings-power-shutdown"),
            &config.shutdown,
            true,
        ),
    ]
    .into_iter()
    .filter_map(|(icon, label, command, ends)| {
        command.clone().map(|command| PowerButton {
            icon,
            label,
            command,
            ends,
        })
    })
    .collect()
}

/// The power buttons, a row each; those that end the session after a line.
pub(super) fn page(settings: Settings, stack: RwSignal<Vec<Page>>) -> Container {
    let close = expect_context::<ClosePanel>();
    let button = move |power: PowerButton| {
        let close = close.clone();

        row(power.label)
            .icon(power.icon)
            .tone(if power.ends {
                Tone::Danger
            } else {
                Tone::Neutral
            })
            .on_click(move || run(&power.command, &close))
    };

    column(below_head())
        .child(head(
            stack,
            t!("settings-power"),
            battery_status(settings),
            mark(Icon::Power),
        ))
        .child(scroll_list(list_height()).children(move || {
            let buttons = settings.config.with(power_commands);
            let line = buttons.iter().position(|b| b.ends).filter(|&at| at > 0);

            buttons
                .into_iter()
                .enumerate()
                .flat_map(|(at, power)| {
                    (Some(at) == line)
                        .then(|| separator().into_any())
                        .into_iter()
                        .chain([button(power).into_any()])
                })
                .collect::<Vec<_>>()
        }))
}
