use super::SubMenu;
use crate::{
    components::{
        IconPosition, divider, format_indicator,
        icons::{Icon, StaticIcon},
        slider_control, styled_button,
    },
    config::SettingsFormat,
    services::{
        ReadOnlyService, Service, ServiceEvent,
        audio::{AudioCommand, AudioService, Port, PortKind, Route},
    },
    theme::use_theme,
    utils::IndicatorState,
    utils::remote_value::{self, Remote},
};
use ashell_i18n::t;
use iced::{
    Alignment, Element, Length, Subscription, SurfaceId, Task, Theme,
    mouse::ScrollDelta,
    widget::{Column, Text, column, container, row, text},
};
use std::time::{Duration, Instant};

pub use crate::services::audio::NORMAL_VOLUME;

const VOL_PERCENT: u32 = NORMAL_VOLUME / 100;

/// How long a requested default device switch may take to show up in
/// `ServerInfo`. After that the post switch command is no longer run for it,
/// e.g. when WirePlumber picked a different device instead.
const SWITCH_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
pub enum Message {
    Event(ServiceEvent<AudioService>),
    DefaultSinkChanged(String, Option<String>),
    DefaultSourceChanged(String, Option<String>),
    ToggleSinkMute,
    SetSinkMute(bool),
    SinkVolumeChanged(remote_value::Message<u32>),
    ToggleSourceMute,
    SetSourceMute(bool),
    SourceVolumeChanged(remote_value::Message<u32>),
    SinksMore(SurfaceId),
    SourcesMore(SurfaceId),
    OpenMore,
    OpenSourceMore,
    ToggleSinksMenu,
    ToggleSourcesMenu,
    ConfigReloaded(AudioSettingsConfig),
}

pub enum Action {
    None,
    Task(Task<Message>),
    ToggleSinksMenu,
    ToggleSourcesMenu,
    CloseMenu(SurfaceId),
    CloseSinksSubMenu,
    CloseSourcesSubMenu,
}

#[derive(Debug, Clone)]
pub struct AudioSettingsConfig {
    pub sinks_more_cmd: Option<String>,
    pub sources_more_cmd: Option<String>,
    pub sink_post_switch_cmd: Option<String>,
    pub source_post_switch_cmd: Option<String>,
    pub volume_step: u8,
    pub max_volume: u8,
    pub indicator_format: SettingsFormat,
    pub microphone_indicator_format: SettingsFormat,
}

impl AudioSettingsConfig {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        sinks_more_cmd: Option<String>,
        sources_more_cmd: Option<String>,
        sink_post_switch_cmd: Option<String>,
        source_post_switch_cmd: Option<String>,
        volume_step: u8,
        max_volume: u8,
        indicator_format: SettingsFormat,
        microphone_indicator_format: SettingsFormat,
    ) -> Self {
        Self {
            sinks_more_cmd,
            sources_more_cmd,
            sink_post_switch_cmd,
            source_post_switch_cmd,
            volume_step,
            max_volume,
            indicator_format,
            microphone_indicator_format,
        }
    }
}

pub struct AudioSettings {
    config: AudioSettingsConfig,
    service: Option<AudioService>,
    pending_sink_switch: Option<(String, Instant)>,
    pending_source_switch: Option<(String, Instant)>,
}

pub struct SubmenuEntry {
    pub name: String,
    pub icon: StaticIcon,
    pub active: bool,
    pub msg: Message,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SliderType {
    Sink,
    Source,
}

impl AudioSettings {
    pub fn new(config: AudioSettingsConfig) -> Self {
        Self {
            config,
            service: None,
            pending_sink_switch: None,
            pending_source_switch: None,
        }
    }

    pub fn current_sink_volume(&self) -> Option<u32> {
        self.service.as_ref().map(|s| s.sink_slider.value())
    }

    pub fn real_sink_volume(&self) -> Option<u32> {
        self.service
            .as_ref()
            .and_then(|s| s.active_sink().map(|d| d.volume))
    }

    pub fn is_sink_muted(&self) -> Option<bool> {
        self.service
            .as_ref()
            .and_then(|s| s.active_sink().map(|d| d.is_mute))
    }

    pub fn vol_max(&self) -> u32 {
        NORMAL_VOLUME * u32::from(self.config.max_volume) / 100
    }

    pub fn volume_adjust(&mut self, up: bool) -> Action {
        let Some(cur) = self.real_sink_volume() else {
            return Action::None;
        };
        let step = u32::from(self.config.volume_step) * VOL_PERCENT;
        let new_vol = if up {
            (cur + step).min(self.vol_max())
        } else {
            cur.saturating_sub(step)
        };
        self.update(Message::SinkVolumeChanged(
            remote_value::Message::RequestAndTimeout(new_vol),
        ))
    }

    pub fn toggle_mute(&mut self) -> Action {
        self.update(Message::ToggleSinkMute)
    }

    pub fn set_sink_mute(&mut self, muted: bool) -> Action {
        self.update(Message::SetSinkMute(muted))
    }

    pub fn speaker_icon(muted: bool, normalised: f32, overdrive: bool) -> StaticIcon {
        if muted {
            StaticIcon::Speaker0
        } else if overdrive {
            StaticIcon::SpeakerOverdrive
        } else {
            match (normalised * 100.0) as u32 {
                0..=33 => StaticIcon::Speaker1,
                34..=66 => StaticIcon::Speaker2,
                _ => StaticIcon::Speaker3,
            }
        }
    }

    pub fn current_source_volume(&self) -> Option<u32> {
        self.service.as_ref().map(|s| s.source_slider.value())
    }

    pub fn real_source_volume(&self) -> Option<u32> {
        self.service
            .as_ref()
            .and_then(|s| s.active_source().map(|d| d.volume))
    }

    pub fn is_source_muted(&self) -> Option<bool> {
        self.service
            .as_ref()
            .and_then(|s| s.active_source().map(|d| d.is_mute))
    }

    pub fn mic_max() -> u32 {
        NORMAL_VOLUME
    }

    pub fn microphone_adjust(&mut self, up: bool) -> Action {
        let Some(cur) = self.real_source_volume() else {
            return Action::None;
        };
        let step = 5 * VOL_PERCENT;
        let new_vol = if up {
            (cur + step).min(Self::mic_max())
        } else {
            cur.saturating_sub(step)
        };
        self.update(Message::SourceVolumeChanged(
            remote_value::Message::RequestAndTimeout(new_vol),
        ))
    }

    pub fn microphone_toggle_mute(&mut self) -> Action {
        self.update(Message::ToggleSourceMute)
    }

    pub fn set_source_mute(&mut self, muted: bool) -> Action {
        self.update(Message::SetSourceMute(muted))
    }

    pub fn microphone_icon(muted: bool) -> StaticIcon {
        if muted {
            StaticIcon::Mic0
        } else {
            StaticIcon::Mic1
        }
    }

    /// The submenu whose device list just became singletons, if any. Sinks
    /// win when both collapsed at once, matching the previous early return.
    fn stale_submenu(has_multiple_sinks: bool, has_multiple_sources: bool) -> Option<SliderType> {
        if !has_multiple_sinks {
            Some(SliderType::Sink)
        } else if !has_multiple_sources {
            Some(SliderType::Source)
        } else {
            None
        }
    }

    /// Consumes the pending switch if `default` is the device it was waiting for.
    fn take_switched(pending: &mut Option<(String, Instant)>, default: &str) -> bool {
        pending.take_if(|(_, requested)| requested.elapsed() > SWITCH_TIMEOUT);
        pending.take_if(|(name, _)| name == default).is_some()
    }

    pub fn update(&mut self, message: Message) -> Action {
        match message {
            Message::Event(event) => match event {
                ServiceEvent::Init(service) => {
                    self.service = Some(service);
                    self.pending_sink_switch = None;
                    self.pending_source_switch = None;

                    Action::None
                }
                ServiceEvent::Update(data) => {
                    if let Some(service) = self.service.as_mut() {
                        let sink_switched =
                            Self::take_switched(&mut self.pending_sink_switch, &data.default_sink);
                        let source_switched = Self::take_switched(
                            &mut self.pending_source_switch,
                            &data.default_source,
                        );

                        service.update(data);

                        if sink_switched && let Some(cmd) = &self.config.sink_post_switch_cmd {
                            crate::utils::launcher::execute_command(cmd);
                        }
                        if source_switched && let Some(cmd) = &self.config.source_post_switch_cmd {
                            crate::utils::launcher::execute_command(cmd);
                        }

                        match Self::stale_submenu(
                            service.has_multiple_sinks(),
                            service.has_multiple_sources(),
                        ) {
                            Some(SliderType::Sink) => return Action::CloseSinksSubMenu,
                            Some(SliderType::Source) => return Action::CloseSourcesSubMenu,
                            None => {}
                        }
                    }
                    Action::None
                }
                ServiceEvent::Error(()) => Action::None,
            },
            Message::ToggleSinkMute => {
                if let Some(service) = self.service.as_mut() {
                    let _ = service.command(AudioCommand::ToggleSinkMute);
                }
                Action::None
            }
            Message::SetSinkMute(muted) => {
                if let Some(service) = self.service.as_mut() {
                    let _ = service.command(AudioCommand::SetSinkMute(muted));
                }
                Action::None
            }
            Message::SinkVolumeChanged(message) => {
                if let Some(service) = self.service.as_mut() {
                    if let Some(value) = message.value() {
                        let _ = service.command(AudioCommand::SinkVolume(value));
                    }
                    return Action::Task(
                        service
                            .sink_slider
                            .update(message)
                            .map(Message::SinkVolumeChanged),
                    );
                }
                Action::None
            }
            Message::DefaultSinkChanged(name, port) => {
                if let Some(service) = self.service.as_mut() {
                    if name != service.default_sink {
                        self.pending_sink_switch = Some((name.clone(), Instant::now()));
                    }
                    let _ = service.command(AudioCommand::DefaultSink(name, port));
                }
                Action::None
            }
            Message::ToggleSourceMute => {
                if let Some(service) = self.service.as_mut() {
                    let _ = service.command(AudioCommand::ToggleSourceMute);
                }
                Action::None
            }
            Message::SetSourceMute(muted) => {
                if let Some(service) = self.service.as_mut() {
                    let _ = service.command(AudioCommand::SetSourceMute(muted));
                }
                Action::None
            }
            Message::SourceVolumeChanged(message) => {
                if let Some(service) = self.service.as_mut() {
                    if let Some(value) = message.value() {
                        let _ = service.command(AudioCommand::SourceVolume(value));
                    }
                    return Action::Task(
                        service
                            .source_slider
                            .update(message)
                            .map(Message::SourceVolumeChanged),
                    );
                }
                Action::None
            }
            Message::DefaultSourceChanged(name, port) => {
                if let Some(service) = self.service.as_mut() {
                    if name != service.default_source {
                        self.pending_source_switch = Some((name.clone(), Instant::now()));
                    }
                    let _ = service.command(AudioCommand::DefaultSource(name, port));
                }
                Action::None
            }
            Message::OpenMore => {
                if let Some(cmd) = &self.config.sinks_more_cmd {
                    crate::utils::launcher::execute_command(cmd);
                }
                Action::None
            }
            Message::OpenSourceMore => {
                if let Some(cmd) = &self.config.sources_more_cmd {
                    crate::utils::launcher::execute_command(cmd);
                }
                Action::None
            }
            Message::SinksMore(id) => {
                if let Some(cmd) = &self.config.sinks_more_cmd {
                    crate::utils::launcher::execute_command(cmd);
                    Action::CloseMenu(id)
                } else {
                    Action::None
                }
            }
            Message::SourcesMore(id) => {
                if let Some(cmd) = &self.config.sources_more_cmd {
                    crate::utils::launcher::execute_command(cmd);
                    Action::CloseMenu(id)
                } else {
                    Action::None
                }
            }
            Message::ToggleSinksMenu => Action::ToggleSinksMenu,
            Message::ToggleSourcesMenu => Action::ToggleSourcesMenu,
            Message::ConfigReloaded(config) => {
                self.config = config;
                Action::None
            }
        }
    }

    pub fn sink_indicator<'a>(&'a self) -> Option<Element<'a, Message>> {
        self.service
            .as_ref()
            .and_then(|service| {
                service.active_sink().map(|sink| {
                    let vol = service.sink_slider.value();
                    let norm = (vol as f32 / NORMAL_VOLUME as f32).min(1.0);
                    let overdrive = vol > NORMAL_VOLUME;
                    (service, Self::speaker_icon(sink.is_mute, norm, overdrive))
                })
            })
            .map(|(service, icon_type)| {
                let volume = service.sink_slider.value();
                format_indicator(
                    self.config.indicator_format,
                    icon_type,
                    Self::vol_text(volume),
                    IndicatorState::Normal,
                    super::Settings::indicator_size(),
                )
                .on_right_press(Message::OpenMore)
                .on_scroll(Self::on_scroll(
                    volume,
                    u32::from(self.config.volume_step) * VOL_PERCENT,
                    self.vol_max(),
                    Message::SinkVolumeChanged,
                ))
                .into()
            })
    }

    pub fn source_indicator<'a>(&'a self) -> Option<Element<'a, Message>> {
        self.service
            .as_ref()
            .and_then(|service| {
                service
                    .active_source()
                    .map(|source| (service, Self::microphone_icon(source.is_mute)))
            })
            .map(|(service, icon_type)| {
                let volume = service.source_slider.value();
                format_indicator(
                    self.config.microphone_indicator_format,
                    icon_type,
                    Self::vol_text(volume),
                    IndicatorState::Normal,
                    super::Settings::indicator_size(),
                )
                .on_right_press(Message::OpenSourceMore)
                .on_scroll(Self::on_scroll(
                    volume,
                    5 * VOL_PERCENT,
                    Self::mic_max(),
                    Message::SourceVolumeChanged,
                ))
                .into()
            })
    }

    pub fn sliders<'a>(
        &'a self,
        sub_menu: Option<SubMenu>,
    ) -> (Option<Element<'a, Message>>, Option<Element<'a, Message>>) {
        if let Some(service) = &self.service {
            let sink_slider = service.active_sink().map(|s| {
                Self::audio_slider(
                    SliderType::Sink,
                    s.is_mute,
                    Message::ToggleSinkMute,
                    &service.sink_slider,
                    &Message::SinkVolumeChanged,
                    u32::from(self.config.volume_step) * VOL_PERCENT,
                    self.vol_max(),
                    if service.has_multiple_sinks() {
                        Some((sub_menu, Message::ToggleSinksMenu))
                    } else {
                        None
                    },
                )
            });

            let source_slider = service.active_source().map(|s| {
                Self::audio_slider(
                    SliderType::Source,
                    s.is_mute,
                    Message::ToggleSourceMute,
                    &service.source_slider,
                    &Message::SourceVolumeChanged,
                    5 * VOL_PERCENT,
                    Self::mic_max(),
                    if service.has_multiple_sources() {
                        Some((sub_menu, Message::ToggleSourcesMenu))
                    } else {
                        None
                    },
                )
            });

            (sink_slider, source_slider)
        } else {
            (None, None)
        }
    }

    pub fn sinks_submenu<'a>(&'a self, id: SurfaceId) -> Option<Element<'a, Message>> {
        self.service.as_ref().map(|service| {
            Self::submenu(
                service
                    .sink_routes()
                    .map(|route| SubmenuEntry {
                        name: Self::route_label(route),
                        icon: route
                            .port
                            .and_then(Self::port_icon)
                            .unwrap_or(StaticIcon::Speaker3),
                        active: route.device.name == service.default_sink && route.is_active(),
                        msg: Message::DefaultSinkChanged(
                            route.device.name.clone(),
                            route.port.map(|p| p.name.clone()),
                        ),
                    })
                    .collect(),
                if self.config.sinks_more_cmd.is_some() {
                    Some(Message::SinksMore(id))
                } else {
                    None
                },
            )
        })
    }

    pub fn sources_submenu<'a>(&'a self, id: SurfaceId) -> Option<Element<'a, Message>> {
        self.service.as_ref().map(|service| {
            Self::submenu(
                service
                    .source_routes()
                    .map(|route| SubmenuEntry {
                        name: Self::route_label(route),
                        icon: route
                            .port
                            .and_then(Self::port_icon)
                            .unwrap_or(StaticIcon::Mic1),
                        active: route.device.name == service.default_source && route.is_active(),
                        msg: Message::DefaultSourceChanged(
                            route.device.name.clone(),
                            route.port.map(|p| p.name.clone()),
                        ),
                    })
                    .collect(),
                if self.config.sources_more_cmd.is_some() {
                    Some(Message::SourcesMore(id))
                } else {
                    None
                },
            )
        })
    }

    fn route_label(route: Route<'_>) -> String {
        match route.port {
            // The node description already names the port when it is the only one,
            // so the prefix is only needed to tell apart ports of the same node
            Some(port) if route.device.ports.len() > 1 => {
                format!("{}: {}", port.description, route.device.description)
            }
            _ => route.device.description.clone(),
        }
    }

    fn port_icon(port: &Port) -> Option<StaticIcon> {
        match port.kind {
            PortKind::Unknown => None,
            PortKind::Aux => Some(StaticIcon::AudioJack),
            PortKind::Speaker => Some(StaticIcon::Speaker3),
            PortKind::Headphones => Some(StaticIcon::Headphones1),
            PortKind::Line => Some(StaticIcon::AudioJack),
            PortKind::Mic => Some(StaticIcon::Mic1),
            PortKind::Headset => Some(StaticIcon::Headset),
            PortKind::Handset => Some(StaticIcon::Phone),
            PortKind::Earpiece => Some(StaticIcon::Ear),
            PortKind::Spdif => Some(StaticIcon::AudioRca),
            PortKind::Hdmi => Some(StaticIcon::MonitorSpeaker),
            PortKind::Tv => Some(StaticIcon::MonitorSpeaker),
            PortKind::Radio => Some(StaticIcon::Radio),
            PortKind::Video => Some(StaticIcon::MonitorSpeaker),
            PortKind::Usb => Some(StaticIcon::Usb),
            PortKind::Bluetooth => Some(StaticIcon::SpeakerBluetooth),
            PortKind::Portable => None,
            PortKind::Handsfree => Some(StaticIcon::Ear),
            PortKind::Car => Some(StaticIcon::Car),
            PortKind::HiFi => Some(StaticIcon::AudioHiFi),
            PortKind::Phone => Some(StaticIcon::Phone),
            PortKind::Network => Some(StaticIcon::SpeakerWireless),
            PortKind::Analog => Some(StaticIcon::AudioRca),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn audio_slider<'a>(
        slider_type: SliderType,
        is_mute: bool,
        toggle_mute: Message,
        volume: &'a Remote<u32>,
        volume_changed: &'a dyn Fn(remote_value::Message<u32>) -> Message,
        step: u32,
        max: u32,
        with_submenu: Option<(Option<SubMenu>, Message)>,
    ) -> Element<'a, Message> {
        let mute_icon = if is_mute {
            match slider_type {
                SliderType::Sink => StaticIcon::Speaker0,
                SliderType::Source => StaticIcon::Mic0,
            }
        } else {
            match slider_type {
                SliderType::Sink => StaticIcon::Speaker3,
                SliderType::Source => StaticIcon::Mic1,
            }
        };

        let mut ctrl = slider_control(
            mute_icon,
            0..=max,
            volume.value(),
            volume_changed,
            Self::on_scroll(volume.value(), step, max, volume_changed),
        )
        .on_icon_press(toggle_mute)
        .on_icon_right_press(match slider_type {
            SliderType::Sink => Message::OpenMore,
            SliderType::Source => Message::OpenSourceMore,
        });

        if max > NORMAL_VOLUME {
            ctrl = ctrl.overdrive(volume.value() > NORMAL_VOLUME);
        }

        if let Some((submenu, msg)) = with_submenu {
            let expanded = match slider_type {
                SliderType::Sink => submenu == Some(SubMenu::Sinks),
                SliderType::Source => submenu == Some(SubMenu::Sources),
            };
            ctrl = ctrl.trailing_toggle(expanded, msg);
        }

        ctrl.into()
    }

    fn on_scroll<F>(
        cur_volume: u32,
        step: u32,
        max: u32,
        make_msg: F,
    ) -> impl Fn(ScrollDelta) -> Message
    where
        F: Fn(remote_value::Message<u32>) -> Message,
    {
        move |delta| {
            let y = crate::utils::scroll_delta_y(delta);
            let new_volume = if y > 0.0 {
                (cur_volume + step).min(max)
            } else {
                cur_volume.saturating_sub(step)
            };
            make_msg(remote_value::Message::RequestAndTimeout(new_volume))
        }
    }

    fn vol_text<'a>(volume: u32) -> Text<'a> {
        text(format!("{}%", volume / VOL_PERCENT))
    }

    fn submenu<'a>(entries: Vec<SubmenuEntry>, more_msg: Option<Message>) -> Element<'a, Message> {
        let space = use_theme(|t| t.space);
        let entries: Element<'a, Message> = Column::with_children(
            entries
                .into_iter()
                .map(|e| {
                    if e.active {
                        container(
                            row![e.icon.to_text(), text(e.name)]
                                .align_y(Alignment::Center)
                                .spacing(space.md)
                                .padding([space.xxs, space.sm]),
                        )
                        .style(|theme: &Theme| container::Style {
                            text_color: Some(theme.palette().success),
                            ..Default::default()
                        })
                        .into()
                    } else {
                        styled_button(e.name)
                            .icon(e.icon, IconPosition::Before)
                            .on_press(e.msg)
                            .width(Length::Fill)
                            .into()
                    }
                })
                .collect::<Vec<_>>(),
        )
        .spacing(space.xxs)
        .into();

        match more_msg {
            Some(more_msg) => column!(
                entries,
                divider(),
                styled_button(t!("settings-more"))
                    .on_press(more_msg)
                    .width(Length::Fill),
            )
            .spacing(space.sm)
            .into(),
            _ => entries,
        }
    }

    pub fn subscription(&self) -> Subscription<Message> {
        AudioService::subscribe().map(Message::Event)
    }

    pub fn active_sink_label(&self) -> Option<String> {
        self.service
            .as_ref()
            .and_then(|s| s.active_sink().map(|d| d.description.clone()))
    }

    pub fn active_source_label(&self) -> Option<String> {
        self.service
            .as_ref()
            .and_then(|s| s.active_source().map(|d| d.description.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::{AudioSettings, SliderType};

    #[test]
    fn stale_submenu_names_only_the_collapsed_side() {
        assert_eq!(
            AudioSettings::stale_submenu(true, true),
            None,
            "both still multiple: nothing to close"
        );
        assert_eq!(
            AudioSettings::stale_submenu(false, true),
            Some(SliderType::Sink)
        );
        assert_eq!(
            AudioSettings::stale_submenu(true, false),
            Some(SliderType::Source)
        );
        assert_eq!(
            AudioSettings::stale_submenu(false, false),
            Some(SliderType::Sink),
            "sinks win when both collapsed at once"
        );
    }
}
