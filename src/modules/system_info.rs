use crate::{
    components::MenuSize,
    components::icons::{StaticIcon, icon},
    components::{scrollable, sub_menu_wrapper},
    config::{
        CpuFormat, DiskFormat, MemoryFormat, ModuleName, SystemInfoIndicator,
        SystemInfoModuleConfig,
    },
    theme::{lerp_color, use_theme},
    utils,
};
use ashell_i18n::t;
use ashell_services::system_info::{
    Cpu, SystemInfo as SystemInfoService, SystemInfoData, SystemInfoOptions, Usage,
};
use iced::{
    Alignment, Element, Length, Subscription, Theme,
    futures::{SinkExt, Stream, StreamExt},
    stream::channel,
    widget::{Column, Row, container, row, text},
};
use iced_anim::{AnimationBuilder, transition::Easing};
use std::{pin::pin, time::Duration};

fn options(config: &SystemInfoModuleConfig) -> SystemInfoOptions {
    SystemInfoOptions {
        interval: Duration::from_secs(config.interval),
        sensor: config.temperature.sensor.clone(),
        mounts: config.disk.mounts.clone(),
    }
}

fn sample(options: &SystemInfoOptions) -> impl Stream<Item = Message> + use<> {
    let service = SystemInfoService::new(options.clone());

    channel(1, async move |mut output| {
        let mut updates = pin!(service.updates());
        while let Some(data) = updates.next().await {
            if output.send(Message::Update(Box::new(data))).await.is_err() {
                return;
            }
        }
    })
}

#[derive(Debug, Clone)]
pub enum Message {
    Update(Box<SystemInfoData>),
    ConfigReloaded(SystemInfoModuleConfig),
}

fn percent(usage: Usage) -> u32 {
    usage.percent() as u32
}

fn cpu_figure(format: &CpuFormat, cpu: &Cpu) -> (String, &'static str) {
    match format {
        CpuFormat::Percentage => ((cpu.usage as u32).to_string(), "%"),
        CpuFormat::Frequency => (
            utils::floor_dp(cpu.frequency / 1000.0, 2).to_string(),
            " GHz",
        ),
    }
}

fn memory_figure(format: &MemoryFormat, usage: Usage) -> (String, &'static str) {
    match format {
        MemoryFormat::Percentage => (percent(usage).to_string(), "%"),
        MemoryFormat::Fraction => (
            format!(
                "{:.2}/{:.2}",
                utils::bytes_to_gib(usage.used),
                utils::bytes_to_gib(usage.total)
            ),
            " GiB",
        ),
        MemoryFormat::Amount => (format!("{:.1}", utils::bytes_to_gib(usage.used)), " GiB"),
    }
}

fn disk_figure(format: &DiskFormat, usage: Usage) -> (String, &'static str) {
    match format {
        DiskFormat::Percentage => (percent(usage).to_string(), "%"),
        DiskFormat::Fraction => (
            format!(
                "{:.2}/{:.2}",
                utils::bytes_to_gb(usage.used),
                utils::bytes_to_gb(usage.total)
            ),
            " GB",
        ),
    }
}

fn celsius(data: &SystemInfoData) -> Option<i32> {
    data.temperature.as_ref().map(|t| t.celsius.round() as i32)
}

fn speed(bytes: u64) -> (u64, &'static str) {
    let kilobytes = bytes / 1000;
    if kilobytes > 1000 {
        (kilobytes / 1000, "MB/s")
    } else {
        (kilobytes, "KB/s")
    }
}

/// Lerps between normal → warning → danger text colors. Input: 0.0 = normal,
/// 1.0 = warning, 2.0 = danger. The intermediate segment lets normal→danger
/// transitions flow through warning rather than cross-fading directly.
fn severity_color(theme: &Theme, t: f32) -> iced::Color {
    let palette = theme.palette();
    let t = t.clamp(0.0, 2.0);
    if t <= 1.0 {
        lerp_color(palette.text, palette.warning, t)
    } else {
        lerp_color(palette.warning, palette.danger, t - 1.0)
    }
}

pub struct SystemInfo {
    config: SystemInfoModuleConfig,
    data: Option<SystemInfoData>,
}

impl SystemInfo {
    pub fn new(config: SystemInfoModuleConfig) -> Self {
        Self { config, data: None }
    }

    pub fn update(&mut self, message: Message) {
        match message {
            Message::Update(mut data) => {
                if data.disks.is_none() {
                    data.disks = self.data.take().and_then(|old| old.disks);
                }
                self.data = Some(*data);
            }
            Message::ConfigReloaded(config) => self.config = config,
        }
    }

    fn info_element<'a>(
        info_icon: StaticIcon,
        label: String,
        value: String,
    ) -> Element<'a, Message> {
        let space = use_theme(|t| t.space);
        row!(
            container(icon(info_icon)).center_x(Length::Fixed(space.lg)),
            text(label).width(Length::Fill),
            text(value)
        )
        .align_y(Alignment::Center)
        .spacing(space.xs)
        .into()
    }

    fn indicator_info_element<'a, V: PartialOrd + 'a>(
        info_icon: StaticIcon,
        (display, unit): (impl std::fmt::Display + 'a, &str),
        threshold: Option<(V, V, V)>,
        prefix: Option<String>,
    ) -> Element<'a, Message> {
        let label = if let Some(prefix) = prefix {
            format!("{prefix} {display}{unit}")
        } else {
            format!("{display}{unit}")
        };
        let (spacing, font_size, animations_enabled) = use_theme(|t| {
            (
                t.space.xxs,
                t.module_font_size(&ModuleName::SystemInfo, t.font_size.md),
                t.animations_enabled,
            )
        });
        let content = move |label: String| {
            row!(icon(info_icon).size(font_size), text(label).size(font_size))
                .spacing(spacing)
                .align_y(Alignment::Center)
        };

        let Some((value, warn_threshold, alert_threshold)) = threshold else {
            return container(content(label)).into();
        };

        // 0.0 = normal, 1.0 = warning, 2.0 = danger. Animating through the
        // warning color on normal→danger transitions mirrors the discrete
        // state machine users expect.
        let target: f32 = if value >= alert_threshold {
            2.0
        } else if value > warn_threshold {
            1.0
        } else {
            0.0
        };

        if animations_enabled {
            AnimationBuilder::new(target, move |t| {
                container(content(label.clone()))
                    .style(move |theme: &Theme| container::Style {
                        text_color: Some(severity_color(theme, t)),
                        ..Default::default()
                    })
                    .into()
            })
            .animation(Easing::EASE.quick())
            .into()
        } else {
            container(content(label))
                .style(move |theme: &Theme| container::Style {
                    text_color: Some(severity_color(theme, target)),
                    ..Default::default()
                })
                .into()
        }
    }

    pub fn menu_view(&'_ self) -> Element<'_, Message> {
        let (font_size, space) = use_theme(|t| (t.font_size, t.space));
        let data = self.data.as_ref();
        let rows =
            |rows: Vec<Element<'static, Message>>| Column::with_children(rows).spacing(space.sm);
        let card = |content: Option<Element<'static, Message>>| content.map(sub_menu_wrapper);
        let figure = |(value, unit): (String, &str)| format!("{value}{unit}");

        let mut resources = Vec::with_capacity(4);
        if let Some(data) = data {
            resources.push(Self::info_element(
                StaticIcon::Cpu,
                t!("system-info-cpu-usage"),
                figure(cpu_figure(&self.config.cpu.format, &data.cpu)),
            ));
            resources.push(Self::info_element(
                StaticIcon::Mem,
                t!("system-info-memory-usage"),
                figure(memory_figure(&self.config.memory.format, data.memory)),
            ));
            resources.push(Self::info_element(
                StaticIcon::Mem,
                t!("system-info-swap-memory-usage"),
                figure(memory_figure(&self.config.memory.format, data.swap)),
            ));
            if let Some(cel) = celsius(data) {
                let units = self.config.temperature.resolved_units();
                resources.push(Self::info_element(
                    StaticIcon::Temp,
                    t!("system-info-temperature"),
                    format!("{}{}", units.convert_celsius(cel), units.symbol()),
                ));
            }
        }

        let disks = data
            .and_then(|data| data.disks.as_deref())
            .unwrap_or_default()
            .iter()
            .map(|disk| {
                Self::info_element(
                    StaticIcon::Drive,
                    t!("system-info-disk-usage", mount = disk.mount.as_str()),
                    figure(disk_figure(&self.config.disk.format, disk.usage)),
                )
            })
            .collect::<Vec<_>>();
        // Bind mounts can add dozens of disks, so the card scrolls past a few.
        let disks = (!disks.is_empty()).then(|| {
            container(scrollable(rows(disks)).spacing(space.xs))
                .max_height(300)
                .into()
        });

        let speed = |bytes: u64| {
            let (value, unit) = speed(bytes);
            format!("{value} {unit}")
        };
        let network = data
            .and_then(|data| data.network.as_ref())
            .map(|network| {
                vec![
                    Self::info_element(
                        StaticIcon::IpAddress,
                        t!("system-info-ip-address"),
                        network.ip.to_string(),
                    ),
                    Self::info_element(
                        StaticIcon::DownloadSpeed,
                        t!("system-info-download-speed"),
                        speed(network.down),
                    ),
                    Self::info_element(
                        StaticIcon::UploadSpeed,
                        t!("system-info-upload-speed"),
                        speed(network.up),
                    ),
                ]
            })
            .map(|network| rows(network).into());

        Column::new()
            .push(text(t!("system-info-heading")).size(font_size.xl))
            .push(card(
                (!resources.is_empty()).then(|| rows(resources).into()),
            ))
            .push(card(disks))
            .push(card(network))
            .spacing(space.md)
            .width(MenuSize::Medium)
            .into()
    }

    pub fn view(&'_ self) -> Element<'_, Message> {
        let spacing = use_theme(|t| t.module_spacing(&ModuleName::SystemInfo, t.space.xxs));
        let data = self.data.as_ref();
        let indicators = self.config.indicators.iter().filter_map(|i| match i {
            SystemInfoIndicator::Cpu => data.map(|data| {
                Self::indicator_info_element(
                    StaticIcon::Cpu,
                    cpu_figure(&self.config.cpu.format, &data.cpu),
                    Some((
                        data.cpu.usage as u32,
                        self.config.cpu.warn_threshold,
                        self.config.cpu.alert_threshold,
                    )),
                    None,
                )
            }),

            SystemInfoIndicator::Memory => data.map(|data| {
                Self::indicator_info_element(
                    StaticIcon::Mem,
                    memory_figure(&self.config.memory.format, data.memory),
                    Some((
                        percent(data.memory),
                        self.config.memory.warn_threshold,
                        self.config.memory.alert_threshold,
                    )),
                    None,
                )
            }),

            SystemInfoIndicator::MemorySwap => data.map(|data| {
                Self::indicator_info_element(
                    StaticIcon::Mem,
                    memory_figure(&self.config.memory.format, data.swap),
                    Some((
                        percent(data.swap),
                        self.config.memory.warn_threshold,
                        self.config.memory.alert_threshold,
                    )),
                    Some(t!("system-info-swap-indicator-prefix")),
                )
            }),

            SystemInfoIndicator::Temperature => data.and_then(celsius).map(|cel| {
                let units = self.config.temperature.resolved_units();
                let value = units.convert_celsius(cel);
                Self::indicator_info_element(
                    StaticIcon::Temp,
                    (value, units.symbol()),
                    Some((
                        value,
                        self.config.temperature.warn_threshold(),
                        self.config.temperature.alert_threshold(),
                    )),
                    None,
                )
            }),
            SystemInfoIndicator::Disk(config) => data
                .and_then(|data| data.disks.as_ref())
                .and_then(|disks| disks.iter().find(|disk| disk.mount == config.path))
                .map(|disk| {
                    Self::indicator_info_element(
                        StaticIcon::Drive,
                        disk_figure(&self.config.disk.format, disk.usage),
                        Some((
                            percent(disk.usage),
                            self.config.disk.warn_threshold,
                            self.config.disk.alert_threshold,
                        )),
                        Some(config.name.as_deref().unwrap_or(&disk.mount).to_string()),
                    )
                }),
            SystemInfoIndicator::IpAddress => {
                data.and_then(|data| data.network.as_ref()).map(|network| {
                    Self::indicator_info_element(
                        StaticIcon::IpAddress,
                        (network.ip.to_string(), ""),
                        None::<(u32, u32, u32)>,
                        None,
                    )
                })
            }
            SystemInfoIndicator::DownloadSpeed => {
                data.and_then(|data| data.network.as_ref()).map(|network| {
                    Self::indicator_info_element(
                        StaticIcon::DownloadSpeed,
                        speed(network.down),
                        None::<(u32, u32, u32)>,
                        None,
                    )
                })
            }
            SystemInfoIndicator::UploadSpeed => {
                data.and_then(|data| data.network.as_ref()).map(|network| {
                    Self::indicator_info_element(
                        StaticIcon::UploadSpeed,
                        speed(network.up),
                        None::<(u32, u32, u32)>,
                        None,
                    )
                })
            }
        });

        Row::with_children(indicators)
            .align_y(Alignment::Center)
            .spacing(spacing)
            .into()
    }

    pub fn subscription(&self) -> Subscription<Message> {
        Subscription::run_with(options(&self.config), sample)
    }
}
