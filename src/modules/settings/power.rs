use std::convert;

use crate::{
    components::{
        ButtonKind, IconPosition, divider, format_indicator,
        icons::{StaticIcon, icon},
        quick_setting_button, slider_control, styled_button,
    },
    config::{PeripheralIndicators, SettingsFormat},
    services::{
        ReadOnlyService, Service, ServiceEvent,
        upower::{
            BatteryData, BatteryDataExt, BatteryHealth, BatteryStatus, Peripheral,
            PeripheralDeviceKindExt, PeripheralExt, PowerProfile, UPowerCommand, UPowerService,
        },
    },
    theme::use_theme,
    utils::{self, IndicatorState, format_duration, remote_value},
};
use ashell_i18n::t;
use iced::{
    Element, Length, Subscription, SurfaceId, Task, Theme,
    alignment::Vertical,
    widget::{Column, Row, column, container, row, text},
};

fn health_text(health: &BatteryHealth) -> String {
    let percentage = health.percentage().round() as i64;
    let energy_full = health.energy_full.round() as i64;
    let energy_full_design = health.energy_full_design.round() as i64;
    t!(
        "settings-power-health",
        percentage = percentage,
        energy_full = energy_full,
        energy_full_design = energy_full_design
    )
}

fn charge_cycles_text(cycles: i32) -> String {
    t!("settings-power-charge-cycles", count = cycles)
}

/// The battery's health and, when known, its charge cycles, each with its
/// icon. Shared by the battery tooltip and the battery menu.
fn health_details(health: &BatteryHealth) -> Vec<(StaticIcon, String)> {
    std::iter::once((StaticIcon::BatteryHealth, health_text(health)))
        .chain(
            health
                .charge_cycles
                .map(|cycles| (StaticIcon::BatteryCycles, charge_cycles_text(cycles))),
        )
        .collect()
}

/// What the system battery's tooltip shows.
pub struct BatteryTooltipInfo {
    pub capacity: u32,
    pub status_label: String,
    pub details: String,
    /// Health and charge cycles, each with its icon.
    pub health_lines: Vec<(StaticIcon, String)>,
}

fn battery_time(battery: &BatteryData) -> Option<String> {
    match battery.status {
        BatteryStatus::Charging(duration) | BatteryStatus::Discharging(duration)
            if battery.capacity < 100 =>
        {
            Some(if duration.is_zero() {
                t!("settings-power-calculating")
            } else {
                format_duration(&duration)
            })
        }
        _ => None,
    }
}

fn format_time_for_battery(battery: &BatteryData) -> String {
    battery_time(battery).unwrap_or_else(|| format!("{}%", battery.capacity))
}

fn format_percentage_and_time(battery: &BatteryData) -> String {
    let capacity = format!("{}%", battery.capacity);
    match battery_time(battery) {
        Some(time) => format!("{capacity} {time}"),
        None => capacity,
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Event(ServiceEvent<UPowerService>),
    ToggleBatteryMenu,
    TogglePowerProfile,
    ToggleChargeLimit,
    ToggleKbdBacklight,
    Suspend(SurfaceId),
    Hibernate(SurfaceId),
    Reboot(SurfaceId),
    Shutdown(SurfaceId),
    Logout(SurfaceId),
    KbdBacklightChanged(remote_value::Message<u32>),
    ConfigReloaded(PowerSettingsConfig),
}

pub enum Action {
    None,
    ToggleBatteryMenu,
    Command(Task<Message>),
    CloseMenu(SurfaceId),
}

#[derive(Debug, Clone)]
pub struct PowerSettingsConfig {
    pub suspend_cmd: String,
    pub hibernate_cmd: Option<String>,
    pub reboot_cmd: String,
    pub shutdown_cmd: String,
    pub logout_cmd: String,
    pub battery_format: SettingsFormat,
    pub battery_hide_when_full: bool,
    pub peripheral_indicators: PeripheralIndicators,
    pub peripheral_battery_format: SettingsFormat,
    pub peripheral_expanded_by_default: bool,
    pub battery_health: bool,
    pub keyboard_backlight_slider: bool,
}

impl PowerSettingsConfig {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        suspend_cmd: String,
        hibernate_cmd: Option<String>,
        reboot_cmd: String,
        shutdown_cmd: String,
        logout_cmd: String,
        battery_format: SettingsFormat,
        battery_hide_when_full: bool,
        peripheral_indicators: PeripheralIndicators,
        peripheral_battery_format: SettingsFormat,
        peripheral_expanded_by_default: bool,
        battery_health: bool,
        keyboard_backlight_slider: bool,
    ) -> Self {
        Self {
            suspend_cmd,
            hibernate_cmd,
            reboot_cmd,
            shutdown_cmd,
            logout_cmd,
            battery_format,
            battery_hide_when_full,
            peripheral_indicators,
            peripheral_battery_format,
            peripheral_expanded_by_default,
            battery_health,
            keyboard_backlight_slider,
        }
    }
}

pub struct PowerSettings {
    pub config: PowerSettingsConfig,
    service: Option<UPowerService>,
}

impl PowerSettings {
    pub fn new(config: PowerSettingsConfig) -> Self {
        Self {
            config,
            service: None,
        }
    }

    pub fn update(&mut self, message: Message) -> Action {
        match message {
            Message::Event(event) => match event {
                ServiceEvent::Init(service) => {
                    self.service = Some(service);
                    Action::None
                }
                ServiceEvent::Update(data) => {
                    if let Some(service) = self.service.as_mut() {
                        service.update(data);
                    }
                    Action::None
                }
                ServiceEvent::Error(()) => Action::None,
            },
            Message::ToggleBatteryMenu => Action::ToggleBatteryMenu,
            Message::ToggleKbdBacklight => {
                if let Some(service) = self.service.as_mut()
                    && let Some(backlight) = service.kbd_backlight.as_mut()
                {
                    let new_value = if backlight.current.value() == 0 {
                        backlight.retained.unwrap_or(backlight.max)
                    } else {
                        backlight.retained = Some(backlight.current.value());
                        0
                    };
                    self.update(Message::KbdBacklightChanged(
                        remote_value::Message::RequestAndTimeout(new_value),
                    ))
                } else {
                    Action::None
                }
            }
            Message::TogglePowerProfile => match self.service.as_mut() {
                Some(service) => Action::Command(
                    service
                        .command(UPowerCommand::TogglePowerProfile)
                        .map(Message::Event),
                ),
                _ => Action::None,
            },
            Message::ToggleChargeLimit => match self.service.as_mut() {
                Some(service) => Action::Command(
                    service
                        .command(UPowerCommand::ToggleChargeLimit)
                        .map(Message::Event),
                ),
                _ => Action::None,
            },
            Message::Suspend(id) => {
                utils::launcher::suspend(&self.config.suspend_cmd);
                Action::CloseMenu(id)
            }
            Message::Hibernate(id) => {
                if let Some(hibernate_cmd) = &self.config.hibernate_cmd {
                    utils::launcher::hibernate(hibernate_cmd);
                }
                Action::CloseMenu(id)
            }
            Message::Reboot(id) => {
                utils::launcher::reboot(&self.config.reboot_cmd);
                Action::CloseMenu(id)
            }
            Message::Shutdown(id) => {
                utils::launcher::shutdown(&self.config.shutdown_cmd);
                Action::CloseMenu(id)
            }
            Message::Logout(id) => {
                utils::launcher::logout(&self.config.logout_cmd);
                Action::CloseMenu(id)
            }
            Message::KbdBacklightChanged(message) => {
                if let Some(service) = self.service.as_mut() {
                    // Send
                    if let Some(value) = message.value() {
                        let _ = service.command(UPowerCommand::SetKbdBacklight(value));
                    }
                    // Drive UI updates
                    if let Some(kbd_backlight) = service.kbd_backlight.as_mut() {
                        return Action::Command(
                            kbd_backlight
                                .current
                                .update(message)
                                .map(Message::KbdBacklightChanged),
                        );
                    }
                }
                Action::None
            }
            Message::ConfigReloaded(config) => {
                self.config = config;
                Action::None
            }
        }
    }

    pub fn menu<'a>(&'a self, id: SurfaceId) -> Element<'a, Message> {
        let space = use_theme(|t| t.space);
        column!(
            styled_button(t!("settings-power-suspend"))
                .icon(StaticIcon::Suspend, IconPosition::Before)
                .on_press(Message::Suspend(id))
                .width(Length::Fill),
            self.config.hibernate_cmd.as_ref().map(|_| {
                styled_button(t!("settings-power-hibernate"))
                    .icon(StaticIcon::Hibernate, IconPosition::Before)
                    .on_press(Message::Hibernate(id))
                    .width(Length::Fill)
            }),
            styled_button(t!("settings-power-reboot"))
                .icon(StaticIcon::Reboot, IconPosition::Before)
                .on_press(Message::Reboot(id))
                .width(Length::Fill),
            styled_button(t!("settings-power-shutdown"))
                .icon(StaticIcon::Power, IconPosition::Before)
                .on_press(Message::Shutdown(id))
                .width(Length::Fill),
            divider(),
            styled_button(t!("settings-power-logout"))
                .icon(StaticIcon::Logout, IconPosition::Before)
                .on_press(Message::Logout(id))
                .width(Length::Fill),
        )
        .padding(space.xs)
        .width(Length::Fill)
        .spacing(space.xs)
        .into()
    }

    /// Peripherals passing the `peripheral_indicators` kind filter, in service
    /// order. The bar mints tooltip indexes over this list, so the tooltip
    /// must resolve them over the same list, not the unfiltered one.
    fn shown_peripherals<'a>(
        peripherals: &'a [Peripheral],
        indicators: &PeripheralIndicators,
    ) -> impl Iterator<Item = &'a Peripheral> {
        let kinds_filter = match indicators {
            PeripheralIndicators::All => None,
            PeripheralIndicators::Specific(kinds) => Some(kinds.as_slice()),
        };
        peripherals
            .iter()
            .filter(move |p| kinds_filter.is_none_or(|kinds| kinds.contains(&p.kind)))
    }

    /// The battery's health and charge cycles, unless `battery_health` hides them.
    fn shown_health(&self, battery: &BatteryData) -> Option<BatteryHealth> {
        battery.health.filter(|_| self.config.battery_health)
    }

    /// The system battery's health and charge cycles, then the peripheral
    /// batteries. `None` when there is nothing to show.
    pub fn battery_menu<'a>(&'a self) -> Option<Element<'a, Message>> {
        let space = use_theme(|t| t.space);
        let service = self.service.as_ref()?;

        let detail_row = |icon_kind: StaticIcon, label: String| -> Element<'a, Message> {
            row![icon(icon_kind), text(label).width(Length::Fill)]
                .align_y(Vertical::Center)
                .spacing(space.sm)
                .into()
        };
        let health = service
            .system_battery
            .and_then(|battery| self.shown_health(&battery))
            .map(|health| {
                Column::with_children(
                    health_details(&health)
                        .into_iter()
                        .map(|(icon_kind, label)| detail_row(icon_kind, label)),
                )
                .spacing(space.xs)
            });

        let peripherals = (!service.peripherals.is_empty()).then(|| {
            Column::with_children(service.peripherals.iter().map(|p| {
                row![
                    icon(p.kind.get_icon()),
                    text(p.name.to_string()).width(Length::Fill),
                    self.menu_indicator(p.data, None, None),
                ]
                .align_y(Vertical::Center)
                .spacing(space.sm)
                .into()
            }))
            .spacing(space.xs)
        });

        match (health, peripherals) {
            (None, None) => None,
            (Some(health), None) => Some(health.into()),
            (None, Some(peripherals)) => Some(peripherals.into()),
            (Some(health), Some(peripherals)) => Some(
                column![health, divider(), peripherals]
                    .spacing(space.sm)
                    .into(),
            ),
        }
    }

    pub fn peripheral_indicators<'a>(&self) -> Vec<Element<'a, Message>> {
        let size = super::Settings::indicator_size();

        let Some(service) = self.service.as_ref() else {
            return Vec::new();
        };

        Self::shown_peripherals(&service.peripherals, &self.config.peripheral_indicators)
            .map(|p| {
                let state = p.data.get_indicator_state();
                let label = match self.config.peripheral_battery_format {
                    SettingsFormat::Time | SettingsFormat::IconAndTime => {
                        format_time_for_battery(&p.data)
                    }
                    SettingsFormat::Name | SettingsFormat::IconAndName => p.name.to_string(),
                    SettingsFormat::PercentageAndTime
                    | SettingsFormat::IconAndPercentageAndTime => {
                        format_percentage_and_time(&p.data)
                    }
                    _ => format!("{}%", p.data.capacity),
                };
                container(format_indicator(
                    self.config.peripheral_battery_format,
                    p.get_icon_state(),
                    text(label),
                    IndicatorState::Normal,
                    size,
                ))
                .style(move |theme: &Theme| container::Style {
                    text_color: Some(match state {
                        IndicatorState::Success => theme.palette().success,
                        IndicatorState::Danger => theme.palette().danger,
                        _ => theme.palette().text,
                    }),
                    ..Default::default()
                })
                .into()
            })
            .collect()
    }

    pub fn battery_indicator<'a>(&self) -> Option<Element<'a, Message>> {
        self.service.as_ref().and_then(|service| {
            service.system_battery.and_then(|battery| {
                if self.config.battery_hide_when_full
                    && matches!(battery.status, BatteryStatus::Full)
                {
                    return None;
                }
                let charge_limit_active = service
                    .charge_limit
                    .as_ref()
                    .is_some_and(|charge_limit| charge_limit.enabled)
                    && !battery.is_discharging;
                let state = if charge_limit_active {
                    IndicatorState::Success
                } else {
                    battery.get_indicator_state()
                };
                let indicator_icon = if charge_limit_active {
                    StaticIcon::BatteryLimit
                } else {
                    battery.get_icon()
                };
                let label: String = match self.config.battery_format {
                    SettingsFormat::Time | SettingsFormat::IconAndTime => {
                        format_time_for_battery(&battery)
                    }
                    SettingsFormat::PercentageAndTime
                    | SettingsFormat::IconAndPercentageAndTime => {
                        format_percentage_and_time(&battery)
                    }
                    _ => format!("{}%", battery.capacity),
                };

                Some(
                    format_indicator(
                        self.config.battery_format,
                        indicator_icon,
                        text(label),
                        state,
                        super::Settings::indicator_size(),
                    )
                    .into(),
                )
            })
        })
    }

    fn menu_indicator<'a>(
        &self,
        battery: BatteryData,
        peripheral_icon: Option<StaticIcon>,
        charge_limit_enabled: Option<bool>,
    ) -> Element<'a, Message> {
        let space = use_theme(|t| t.space);
        let charge_limit_active = charge_limit_enabled == Some(true) && !battery.is_discharging;
        let state = if charge_limit_active {
            IndicatorState::Success
        } else {
            battery.get_indicator_state()
        };

        container({
            let battery_info = container(
                Row::with_capacity(3)
                    .push(peripheral_icon.map(icon))
                    .push(icon(if charge_limit_active {
                        StaticIcon::BatteryLimit
                    } else {
                        battery.get_icon()
                    }))
                    .push(text(format!("{}%", battery.capacity)))
                    .spacing(space.xxs),
            )
            .style(move |theme: &Theme| container::Style {
                text_color: Some(match state {
                    IndicatorState::Success => theme.palette().success,
                    IndicatorState::Danger => theme.palette().danger,
                    _ => theme.palette().text,
                }),
                ..Default::default()
            });

            match battery.status {
                BatteryStatus::Charging(remaining)
                    if battery.capacity < 95 && !remaining.is_zero() =>
                {
                    row!(
                        battery_info,
                        text(t!(
                            "settings-power-full-in",
                            duration = format_duration(&remaining)
                        ))
                    )
                    .spacing(space.md)
                }
                BatteryStatus::Discharging(remaining)
                    if battery.capacity < 95 && !remaining.is_zero() =>
                {
                    row!(
                        battery_info,
                        text(t!(
                            "settings-power-empty-in",
                            duration = format_duration(&remaining)
                        ))
                    )
                    .spacing(space.md)
                }
                _ => row!(battery_info),
            }
        })
        .padding([space.xs, space.xxs])
        .into()
    }

    pub fn battery_menu_indicator<'a>(&self) -> Option<Element<'a, Message>> {
        self.service.as_ref().and_then(|service| {
            service
                .system_battery
                .map(|battery| {
                    let charge_limit_enabled = service.charge_limit.as_ref().map(|c| c.enabled);
                    let indicator = self.menu_indicator(battery, None, charge_limit_enabled);

                    // Clickable whenever the battery menu has something to show.
                    let indicator: Element<_> = if self.shown_health(&battery).is_some()
                        || !service.peripherals.is_empty()
                    {
                        styled_button(indicator)
                            .kind(ButtonKind::Solid)
                            .on_press(Message::ToggleBatteryMenu)
                            .into()
                    } else {
                        indicator
                    };

                    indicator
                })
                .or_else(|| {
                    if let Some(peripheral) = service.peripherals.first() {
                        let indicator = self.menu_indicator(
                            peripheral.data,
                            Some(peripheral.kind.get_icon()),
                            None,
                        );

                        Some(if service.peripherals.len() > 1 {
                            styled_button(indicator)
                                .kind(ButtonKind::Solid)
                                .on_press(Message::ToggleBatteryMenu)
                                .into()
                        } else {
                            indicator
                        })
                    } else {
                        None
                    }
                })
        })
    }

    pub fn power_profile_indicator<'a>(&'a self) -> Option<Element<'a, Message>> {
        let size = super::Settings::indicator_size();
        self.service
            .as_ref()
            .and_then(|service| match service.power_profile {
                PowerProfile::Balanced => None,
                PowerProfile::Performance => Some(
                    container(icon(StaticIcon::Performance).size(size))
                        .style(|theme: &Theme| container::Style {
                            text_color: Some(theme.palette().danger),
                            ..Default::default()
                        })
                        .into(),
                ),
                PowerProfile::PowerSaver => Some(
                    container(icon(StaticIcon::PowerSaver).size(size))
                        .style(|theme: &Theme| container::Style {
                            text_color: Some(theme.palette().success),
                            ..Default::default()
                        })
                        .into(),
                ),
                PowerProfile::Unknown => None,
            })
    }

    #[allow(clippy::type_complexity)]
    pub fn quick_setting_button<'a>(
        &'a self,
    ) -> Option<(Element<'a, Message>, Option<(bool, Element<'a, Message>)>)> {
        self.service.as_ref().and_then(|service| {
            if !matches!(service.power_profile, PowerProfile::Unknown) {
                Some((
                    quick_setting_button(
                        convert::Into::<StaticIcon>::into(service.power_profile),
                        match service.power_profile {
                            PowerProfile::Balanced => t!("settings-power-profile-balanced"),
                            PowerProfile::Performance => t!("settings-power-profile-performance"),
                            PowerProfile::PowerSaver => t!("settings-power-profile-power-saver"),
                            PowerProfile::Unknown => String::new(),
                        },
                        None,
                        true,
                        Message::TogglePowerProfile,
                        None,
                        None,
                        None,
                    ),
                    None,
                ))
            } else {
                None
            }
        })
    }

    pub fn charge_limit_quick_setting_button<'a>(
        &'a self,
    ) -> Option<(Element<'a, Message>, Option<Element<'a, Message>>)> {
        self.service.as_ref().and_then(|service| {
            service.charge_limit.as_ref().map(|charge_limit| {
                (
                    quick_setting_button(
                        StaticIcon::BatteryLimitQuickSetting,
                        t!("settings-power-charge-limit"),
                        None,
                        charge_limit.enabled,
                        Message::ToggleChargeLimit,
                        None,
                        None,
                        None,
                    ),
                    None,
                )
            })
        })
    }

    pub fn kbd_backlight_slider<'a>(&'a self) -> Option<Element<'a, Message>> {
        if !self.config.keyboard_backlight_slider {
            return None;
        }
        let backlight = self.service.as_ref()?.kbd_backlight.as_ref()?;
        let current = backlight.current.value();
        Some(
            slider_control(
                if current != 0 {
                    StaticIcon::KeyboardBacklightOn
                } else {
                    StaticIcon::KeyboardBacklightOff
                },
                0..=backlight.max,
                current,
                Message::KbdBacklightChanged,
                move |delta| {
                    let y = crate::utils::scroll_delta_y(delta);
                    let step = (5 * backlight.max / 100).max(1);
                    let new = if y > 0.0 {
                        (current + step).min(backlight.max)
                    } else {
                        current.saturating_sub(step)
                    };
                    Message::KbdBacklightChanged(remote_value::Message::RequestAndTimeout(new))
                },
            )
            .on_icon_press(Message::ToggleKbdBacklight)
            .into(),
        )
    }

    pub fn subscription(&self) -> Subscription<Message> {
        UPowerService::subscribe().map(Message::Event)
    }

    pub fn battery_tooltip_info(&self) -> Option<BatteryTooltipInfo> {
        self.service.as_ref().and_then(|service| {
            service.system_battery.map(|battery| {
                let capacity = battery.capacity as u32;
                let status_label = match battery.status {
                    BatteryStatus::Charging(_) => t!("settings-power-status-charging"),
                    BatteryStatus::Discharging(_) => t!("settings-power-status-discharging"),
                    BatteryStatus::NotCharging => t!("settings-power-status-not-charging"),
                    BatteryStatus::Unknown => t!("settings-power-status-unknown"),
                    BatteryStatus::Full => t!("settings-power-status-full"),
                };
                let details = if battery.capacity < 95 {
                    battery_time(&battery).unwrap_or_default()
                } else {
                    String::new()
                };
                let health_lines = self
                    .shown_health(&battery)
                    .map(|health| health_details(&health))
                    .unwrap_or_default();
                BatteryTooltipInfo {
                    capacity,
                    status_label,
                    details,
                    health_lines,
                }
            })
        })
    }

    pub fn peripheral_battery_tooltip_info(
        &self,
        index: usize,
    ) -> Option<(String, u32, StaticIcon)> {
        self.service.as_ref().and_then(|service| {
            Self::shown_peripherals(&service.peripherals, &self.config.peripheral_indicators)
                .nth(index)
                .map(|p| {
                    let capacity = p.data.capacity as u32;
                    (p.name.clone(), capacity, p.get_icon_state())
                })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{BatteryData, BatteryStatus, Peripheral, PowerSettings};
    use crate::config::PeripheralIndicators;
    use crate::services::upower::PeripheralDeviceKind;

    fn peripheral(name: &str, kind: PeripheralDeviceKind) -> Peripheral {
        Peripheral {
            name: name.to_string(),
            kind,
            data: BatteryData {
                capacity: 50,
                status: BatteryStatus::Unknown,
                is_discharging: true,
                health: None,
            },
            path: Default::default(),
        }
    }

    fn names<'a>(peripherals: &'a [Peripheral], indicators: &PeripheralIndicators) -> Vec<&'a str> {
        PowerSettings::shown_peripherals(peripherals, indicators)
            .map(|p| p.name.as_str())
            .collect()
    }

    #[test]
    fn specific_filter_keeps_only_matching_kinds_in_order() {
        let peripherals = vec![
            peripheral("keys", PeripheralDeviceKind::Keyboard),
            peripheral("mouse", PeripheralDeviceKind::Mouse),
            peripheral("buds", PeripheralDeviceKind::Headphones),
            peripheral("pad", PeripheralDeviceKind::Gamepad),
        ];
        let specific = PeripheralIndicators::Specific(vec![PeripheralDeviceKind::Mouse]);
        // Index 0 over the filtered list is the mouse, not the keyboard that
        // sits at index 0 in the unfiltered service list.
        assert_eq!(names(&peripherals, &specific), ["mouse"]);
        assert_eq!(
            names(&peripherals, &PeripheralIndicators::All),
            ["keys", "mouse", "buds", "pad"]
        );
    }
}
