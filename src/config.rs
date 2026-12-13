use crate::app::Message;
use crate::services::upower::PeripheralDeviceKind;
use crate::theme::Space;
use ashell_i18n::{TemperatureUnit, UnitSystem, unit_system};
use ashell_services::updates::Format as UpdatesFormat;
use hex_color::HexColor;
use iced::futures::StreamExt;
use iced::{Color, Subscription, futures::SinkExt, stream::channel, theme::palette};
use inotify::EventMask;
use inotify::Inotify;
use inotify::WatchMask;
use log::{debug, error, info, warn};
use regex::Regex;
use serde::{
    Deserialize, Deserializer,
    de::{self, MapAccess, Visitor},
};
use serde_with::DisplayFromStr;
use serde_with::serde_as;
use std::path::PathBuf;
use std::time::Duration;
use std::{collections::HashMap, error::Error, ops::Deref, path::Path};
use tokio::time::sleep;

pub const DEFAULT_CONFIG_FILE_PATH: &str = "~/.config/ashell/config.toml";

/// Built-in power commands. The launcher only applies its `loginctl` fallback
/// when a configured command still matches one of these defaults exactly.
pub const DEFAULT_SHUTDOWN_CMD: &str = "shutdown now";
pub const DEFAULT_SUSPEND_CMD: &str = "systemctl suspend";
pub const DEFAULT_REBOOT_CMD: &str = "systemctl reboot";

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum LogTarget {
    #[default]
    File,
    Stdout,
    Stderr,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct LoggingConfig {
    pub level: String,
    pub target: LogTarget,
    pub directory: Option<PathBuf>,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            level: "warn".to_owned(),
            target: LogTarget::default(),
            directory: None,
        }
    }
}

impl LoggingConfig {
    pub fn log_directory(&self) -> anyhow::Result<PathBuf> {
        let default_directory = || crate::xdg::private_dir(true);

        match &self.directory {
            Some(directory) => expand_path(directory.clone()).or_else(|e| {
                eprintln!(
                    "ashell: warning: cannot expand logging.directory {directory:?}: {e}, using the default"
                );
                default_directory()
            }),
            None => default_directory(),
        }
    }
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Config {
    pub logging: LoggingConfig,
    pub language: Option<String>,
    pub region: Option<String>,
    pub position: Position,
    pub layer: Layer,
    pub outputs: Outputs,
    pub modules: Modules,
    #[serde(rename = "CustomModule")]
    pub custom_modules: Vec<CustomModuleDef>,
    pub updates: Option<UpdatesModuleConfig>,
    pub workspaces: WorkspacesModuleConfig,
    pub window_title: WindowTitleConfig,
    pub system_info: SystemInfoModuleConfig,
    pub notifications: NotificationsModuleConfig,
    pub tray: TrayModuleConfig,
    pub tempo: TempoModuleConfig,
    pub settings: SettingsModuleConfig,
    pub appearance: Appearance,
    pub media_player: MediaPlayerModuleConfig,
    pub keyboard_layout: KeyboardLayoutModuleConfig,
    pub keyboard_locks: KeyboardLocksModuleConfig,
    pub animations: AnimationsConfig,
    pub enable_esc_key: bool,
    pub osd: OsdConfig,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct AnimationsConfig {
    pub enabled: bool,
}

impl Config {
    fn validate(&mut self) {
        self.appearance.bar.margin.validate("appearance.bar.margin");
        self.appearance
            .bar
            .padding
            .validate("appearance.bar.padding");
        self.appearance.bar.border.validate("appearance.bar.border");
        self.appearance.modules.validate(&self.custom_modules);
        let backdrop = &mut self.appearance.menu.backdrop;
        if !backdrop.is_finite() || *backdrop < 0.0 || *backdrop > 1.0 {
            warn!("appearance.menu.backdrop ({backdrop}) is outside 0.0..=1.0, clamping it");
            *backdrop = if *backdrop > 1.0 { 1.0 } else { 0.0 };
        }
        self.system_info.validate();
        self.tempo.validate();
        self.settings.validate();
        self.media_player.validate();
        self.notifications.validate();
    }
}

#[derive(Deserialize, Clone, Debug)]
pub struct UpdatesModuleConfig {
    pub check_cmd: String,
    pub update_cmd: String,
    #[serde(default = "UpdatesModuleConfig::default_interval")]
    pub interval: u64,
    #[serde(default)]
    pub format: UpdatesFormat,
}

impl UpdatesModuleConfig {
    const fn default_interval() -> u64 {
        3600
    }
}

#[derive(Deserialize, Copy, Clone, Default, PartialEq, Eq, Debug)]
pub enum WorkspaceVisibilityMode {
    #[default]
    All,
    MonitorSpecific,
    MonitorSpecificExclusive,
}

#[derive(Deserialize, Copy, Clone, Default, PartialEq, Eq, Debug)]
pub enum WorkspaceIndicatorFormat {
    #[default]
    Name,
    NameAndIcons,
}

#[derive(Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct WorkspacesModuleConfig {
    pub visibility_mode: WorkspaceVisibilityMode,
    pub indicator_format: WorkspaceIndicatorFormat,
    pub group_by_monitor: bool,
    pub enable_workspace_filling: bool,
    pub disable_special_workspaces: bool,
    pub max_workspaces: Option<u32>,
    pub workspace_names: Vec<String>,
    pub enable_virtual_desktops: bool,
    pub invert_scroll_direction: Option<InvertScrollDirection>,
}

#[derive(Deserialize, Copy, Clone, Default, PartialEq, Eq, Debug)]
pub enum InvertScrollDirection {
    #[default]
    All,
    Mouse,
    Trackpad,
}

#[derive(Deserialize, Copy, Clone, Default, PartialEq, Eq, Debug)]
pub enum WindowTitleMode {
    #[default]
    Title,
    Class,
    InitialTitle,
    InitialClass,
}

#[derive(Deserialize, Copy, Clone, Debug)]
#[serde(default)]
pub struct WindowTitleConfig {
    pub mode: WindowTitleMode,
    pub truncate_title_after_length: u32,
}

impl Default for WindowTitleConfig {
    fn default() -> Self {
        Self {
            mode: Default::default(),
            truncate_title_after_length: 150,
        }
    }
}

#[derive(Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct KeyboardLayoutModuleConfig {
    pub labels: HashMap<String, String>,
}

#[derive(Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LockVisibility {
    Hidden,
    #[default]
    ActiveOnly,
    AlwaysVisible,
}

#[derive(Deserialize, Clone, Debug, Default, PartialEq, Eq)]
#[serde(default)]
pub struct KeyboardLocksModuleConfig {
    pub caps_lock: LockVisibility,
    pub num_lock: LockVisibility,
    pub scroll_lock: LockVisibility,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct SystemInfoCpu {
    pub warn_threshold: u32,
    pub alert_threshold: u32,

    pub format: CpuFormat,
}

fn validate_thresholds<T: PartialOrd + Copy + std::fmt::Display>(
    warn: &mut T,
    alert: &mut T,
    name: &str,
) {
    if *warn >= *alert {
        warn!(
            "{name} warn_threshold ({warn}) >= alert_threshold ({alert}), setting both to {alert}"
        );
        *warn = *alert;
    }
}

impl SystemInfoCpu {
    fn validate(&mut self) {
        validate_thresholds(&mut self.warn_threshold, &mut self.alert_threshold, "CPU");
    }
}

impl Default for SystemInfoCpu {
    fn default() -> Self {
        Self {
            warn_threshold: 60,
            alert_threshold: 80,
            format: CpuFormat::Percentage,
        }
    }
}

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct SystemInfoMemory {
    pub warn_threshold: u32,
    pub alert_threshold: u32,
    pub format: MemoryFormat,
}

impl SystemInfoMemory {
    fn validate(&mut self) {
        validate_thresholds(
            &mut self.warn_threshold,
            &mut self.alert_threshold,
            "Memory",
        );
    }
}

impl Default for SystemInfoMemory {
    fn default() -> Self {
        Self {
            warn_threshold: 70,
            alert_threshold: 85,
            format: MemoryFormat::Percentage,
        }
    }
}

const DEFAULT_TEMP_WARN_CELSIUS: i32 = 60;
const DEFAULT_TEMP_ALERT_CELSIUS: i32 = 80;

#[derive(Deserialize, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum TemperatureSensorType {
    #[default]
    Cpu,
    Gpu,
    Acpi,
    Nvme,
}

/// A type keyword (auto-detected) or an exact sensor label.
#[derive(Deserialize, Clone, Debug, PartialEq, Eq, Hash)]
#[serde(untagged)]
pub enum TemperatureSensor {
    Type(TemperatureSensorType),
    Label(String),
}

impl Default for TemperatureSensor {
    fn default() -> Self {
        Self::Type(TemperatureSensorType::default())
    }
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct SystemInfoTemperature {
    warn_threshold: Option<i32>,
    alert_threshold: Option<i32>,
    pub sensor: TemperatureSensor,
    units: Option<TemperatureUnit>,
}

impl SystemInfoTemperature {
    pub fn resolved_units(&self) -> TemperatureUnit {
        self.units
            .unwrap_or_else(|| unit_system().temperature_unit())
    }

    pub fn warn_threshold(&self) -> i32 {
        self.warn_threshold.unwrap_or_else(|| {
            self.resolved_units()
                .convert_celsius(DEFAULT_TEMP_WARN_CELSIUS)
        })
    }

    pub fn alert_threshold(&self) -> i32 {
        self.alert_threshold.unwrap_or_else(|| {
            self.resolved_units()
                .convert_celsius(DEFAULT_TEMP_ALERT_CELSIUS)
        })
    }

    fn validate(&mut self) {
        if let (Some(warn), Some(alert)) = (&mut self.warn_threshold, &mut self.alert_threshold) {
            validate_thresholds(warn, alert, "Temperature");
        }
    }
}

#[derive(Clone, Debug, Deserialize, Default)]
pub enum DiskFormat {
    #[default]
    Percentage,
    Fraction,
}

#[derive(Clone, Debug, Deserialize, Default)]
pub enum MemoryFormat {
    #[default]
    Percentage,
    Amount,
    Fraction,
}

#[derive(Clone, Debug, Deserialize, Default)]
pub enum CpuFormat {
    #[default]
    Percentage,
    Frequency,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct SystemInfoDisk {
    pub warn_threshold: u32,
    pub alert_threshold: u32,
    pub format: DiskFormat,
    pub mounts: Option<Vec<String>>,
}

impl SystemInfoDisk {
    fn validate(&mut self) {
        validate_thresholds(&mut self.warn_threshold, &mut self.alert_threshold, "Disk");
    }
}

impl Default for SystemInfoDisk {
    fn default() -> Self {
        Self {
            warn_threshold: 80,
            alert_threshold: 90,
            format: DiskFormat::Percentage,
            mounts: None,
        }
    }
}

#[derive(Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SystemInfoDiskIndicatorConfig {
    #[serde(rename = "Disk")]
    pub path: String,
    #[serde(rename = "Name")]
    pub name: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub enum SystemInfoIndicator {
    Cpu,
    Memory,
    MemorySwap,
    Temperature,
    IpAddress,
    DownloadSpeed,
    UploadSpeed,
    #[serde(untagged)]
    Disk(SystemInfoDiskIndicatorConfig),
}

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct SystemInfoModuleConfig {
    pub indicators: Vec<SystemInfoIndicator>,
    #[serde(default = "SystemInfoModuleConfig::default_interval")]
    pub interval: u64,
    pub cpu: SystemInfoCpu,
    pub memory: SystemInfoMemory,
    pub temperature: SystemInfoTemperature,
    pub disk: SystemInfoDisk,
}

impl SystemInfoModuleConfig {
    const fn default_interval() -> u64 {
        5
    }

    fn validate(&mut self) {
        if self.interval == 0 {
            warn!("SystemInfoModuleConfig.interval is 0, setting to 1");
            self.interval = 1;
        }
        self.cpu.validate();
        self.memory.validate();
        self.temperature.validate();
        self.disk.validate();
    }
}

impl Default for SystemInfoModuleConfig {
    fn default() -> Self {
        Self {
            indicators: vec![
                SystemInfoIndicator::Cpu,
                SystemInfoIndicator::Memory,
                SystemInfoIndicator::Temperature,
            ],
            interval: Self::default_interval(),
            cpu: SystemInfoCpu::default(),
            memory: SystemInfoMemory::default(),
            temperature: SystemInfoTemperature::default(),
            disk: SystemInfoDisk::default(),
        }
    }
}

#[derive(Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToastPosition {
    TopLeft,
    #[default]
    TopRight,
    TopCenter,
    BottomLeft,
    BottomRight,
    BottomCenter,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct NotificationsModuleConfig {
    pub format: String,
    pub show_timestamps: bool,
    pub show_bodies: bool,
    pub grouped: bool,
    pub toast: bool,
    pub toast_position: ToastPosition,
    pub toast_timeout: u64,
    pub toast_limit: usize,
    pub toast_max_height: u32,
    pub history_limit: usize,
    pub toast_timeout_bar: bool,
    pub blocklist: Vec<RegexCfg>,
}
impl Default for NotificationsModuleConfig {
    fn default() -> Self {
        Self {
            format: "%H:%M".to_string(),
            show_timestamps: true,
            show_bodies: true,
            grouped: false,
            toast: true,
            toast_position: ToastPosition::default(),
            toast_timeout: 5000,
            toast_limit: 5,
            toast_max_height: 150,
            history_limit: 200,
            toast_timeout_bar: false,
            blocklist: vec![],
        }
    }
}

impl NotificationsModuleConfig {
    fn validate(&mut self) {
        let clamped = self.history_limit.clamp(1, 1000);
        if self.history_limit != clamped {
            warn!(
                "notifications.history_limit ({}) out of range 1..=1000, clamping to {clamped}",
                self.history_limit
            );
            self.history_limit = clamped;
        }

        // A toast leaves with its notification, so the history keeps at least
        // what the toasts show.
        if self.history_limit < self.toast_limit {
            let raised = self.toast_limit.min(1000);
            warn!(
                "notifications.history_limit ({}) below toast_limit ({}), raising it to {raised}",
                self.history_limit, self.toast_limit
            );
            self.history_limit = raised;
        }
    }
}

#[derive(Deserialize, Clone, Debug, PartialEq, Eq)]
pub enum TrayClickAction {
    Open,
    Menu,
}

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct TrayModuleConfig {
    pub blocklist: Vec<RegexCfg>,
    pub right_click: Option<TrayClickAction>,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct TempoModuleConfig {
    pub clock_format: String,
    #[serde(default)]
    pub formats: Vec<String>,
    #[serde(default)]
    pub timezones: Vec<String>,
    #[serde(default)]
    pub weather_location: Option<WeatherLocation>,
    pub weather_indicator: WeatherIndicator,
    #[serde(default)]
    pub wind_speed_unit: Option<WindSpeedUnit>,
}

impl TempoModuleConfig {
    pub fn resolved_wind_speed_unit(&self) -> WindSpeedUnit {
        match self.wind_speed_unit {
            Some(unit) => unit,
            None => match unit_system() {
                UnitSystem::Imperial => WindSpeedUnit::Mph,
                UnitSystem::Metric => WindSpeedUnit::Kmh,
            },
        }
    }

    fn validate(&mut self) {
        if let Some(WeatherLocation::Coordinates(lat, lon)) = &mut self.weather_location {
            let clamped_lat = lat.clamp(-90.0, 90.0);
            let clamped_lon = lon.clamp(-180.0, 180.0);
            if *lat != clamped_lat || *lon != clamped_lon {
                warn!(
                    "tempo.weather_location latitude ({lat}) must be in -90..=90 and longitude ({lon}) in -180..=180, setting to ({clamped_lat}, {clamped_lon})"
                );
                *lat = clamped_lat;
                *lon = clamped_lon;
            }
        }
    }
}

#[derive(Deserialize, Default, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WindSpeedUnit {
    #[default]
    Kmh,
    Mph,
    Ms,
}

impl WindSpeedUnit {
    pub fn symbol(self) -> &'static str {
        match self {
            Self::Kmh => "km/h",
            Self::Mph => "mph",
            Self::Ms => "m/s",
        }
    }
}

#[derive(Deserialize, Default, Clone, Debug, PartialEq, Eq)]
pub enum WeatherIndicator {
    #[default]
    IconAndTemperature,
    Icon,
    None,
}

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
pub enum WeatherLocation {
    #[default]
    Current,
    City(String),
    Coordinates(f32, f32),
}

impl Default for TempoModuleConfig {
    fn default() -> Self {
        Self {
            clock_format: "%a %d %b %R".to_string(),
            formats: vec![],
            timezones: vec![],
            weather_location: None,
            weather_indicator: WeatherIndicator::IconAndTemperature,
            wind_speed_unit: None,
        }
    }
}

#[derive(Deserialize, Clone, Debug, PartialEq, Eq)]
pub enum SettingsIndicator {
    IdleInhibitor,
    PowerProfile,
    Audio,
    Microphone,
    Network,
    Vpn,
    Bluetooth,
    Battery,
    PeripheralBattery,
    Brightness,
}

#[derive(Deserialize, Copy, Clone, Default, PartialEq, Eq, Debug)]
pub enum SettingsFormat {
    Icon,
    #[serde(alias = "Value")]
    Percentage,
    #[default]
    #[serde(alias = "IconAndValue")]
    IconAndPercentage,
    Time,
    IconAndTime,
    Name,
    IconAndName,
    PercentageAndTime,
    IconAndPercentageAndTime,
}

#[derive(Deserialize, Copy, Clone, Default, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum NetworkBackend {
    #[default]
    Auto,
    Disabled,
}

#[derive(Deserialize, Clone, Default, PartialEq, Eq, Debug)]
pub enum PeripheralIndicators {
    #[default]
    All,
    Specific(Vec<PeripheralDeviceKind>),
}

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct SettingsModuleConfig {
    #[serde(default, deserialize_with = "empty_string_as_none")]
    pub lock_cmd: Option<String>,
    pub shutdown_cmd: String,
    pub suspend_cmd: String,
    #[serde(default, deserialize_with = "empty_string_as_none")]
    pub hibernate_cmd: Option<String>,
    pub reboot_cmd: String,
    pub logout_cmd: String,
    pub battery_format: SettingsFormat,
    pub battery_hide_when_full: bool,
    pub peripheral_indicators: PeripheralIndicators,
    pub peripheral_battery_format: SettingsFormat,
    pub peripheral_expanded_by_default: bool,
    pub battery_health: bool,
    pub volume_step: u8,
    pub max_volume: u8,
    pub audio_indicator_format: SettingsFormat,
    pub microphone_indicator_format: SettingsFormat,
    pub network_indicator_format: SettingsFormat,
    pub network_backend: NetworkBackend,
    pub wifi_password_agent: bool,
    pub bluetooth_indicator_format: SettingsFormat,
    pub brightness_indicator_format: SettingsFormat,
    #[serde(default, deserialize_with = "empty_string_as_none")]
    pub audio_sinks_more_cmd: Option<String>,
    #[serde(default, deserialize_with = "empty_string_as_none")]
    pub audio_sources_more_cmd: Option<String>,
    #[serde(default, deserialize_with = "empty_string_as_none")]
    pub audio_sink_post_switch_cmd: Option<String>,
    #[serde(default, deserialize_with = "empty_string_as_none")]
    pub audio_source_post_switch_cmd: Option<String>,
    #[serde(default, deserialize_with = "empty_string_as_none")]
    pub wifi_more_cmd: Option<String>,
    #[serde(default, deserialize_with = "empty_string_as_none")]
    pub vpn_more_cmd: Option<String>,
    #[serde(default, deserialize_with = "empty_string_as_none")]
    pub bluetooth_more_cmd: Option<String>,
    pub remove_airplane_btn: bool,
    pub remove_idle_btn: bool,
    pub remove_dnd_btn: bool,
    pub enable_tooltips: bool,
    pub indicators: Vec<SettingsIndicator>,
    #[serde(rename = "CustomButton")]
    pub custom_buttons: Vec<SettingsCustomButton>,
    pub keyboard_backlight_slider: bool,
}

impl Default for SettingsModuleConfig {
    fn default() -> Self {
        Self {
            lock_cmd: Default::default(),
            shutdown_cmd: DEFAULT_SHUTDOWN_CMD.to_string(),
            suspend_cmd: DEFAULT_SUSPEND_CMD.to_string(),
            hibernate_cmd: Default::default(),
            reboot_cmd: DEFAULT_REBOOT_CMD.to_string(),
            logout_cmd: "loginctl kill-user $(whoami)".to_string(),
            battery_format: SettingsFormat::IconAndPercentage,
            battery_hide_when_full: false,
            peripheral_indicators: Default::default(),
            peripheral_battery_format: SettingsFormat::Icon,
            peripheral_expanded_by_default: false,
            battery_health: true,
            volume_step: 5,
            max_volume: 100,
            audio_indicator_format: SettingsFormat::Icon,
            microphone_indicator_format: SettingsFormat::Icon,
            network_indicator_format: SettingsFormat::Icon,
            network_backend: NetworkBackend::Auto,
            wifi_password_agent: true,
            bluetooth_indicator_format: SettingsFormat::Icon,
            brightness_indicator_format: SettingsFormat::Icon,
            audio_sinks_more_cmd: Default::default(),
            audio_sources_more_cmd: Default::default(),
            audio_sink_post_switch_cmd: Default::default(),
            audio_source_post_switch_cmd: Default::default(),
            wifi_more_cmd: Default::default(),
            vpn_more_cmd: Default::default(),
            bluetooth_more_cmd: Default::default(),
            remove_airplane_btn: Default::default(),
            remove_idle_btn: Default::default(),
            remove_dnd_btn: Default::default(),
            enable_tooltips: true,
            indicators: vec![
                SettingsIndicator::IdleInhibitor,
                SettingsIndicator::PowerProfile,
                SettingsIndicator::Audio,
                SettingsIndicator::Microphone,
                SettingsIndicator::Bluetooth,
                SettingsIndicator::Network,
                SettingsIndicator::Vpn,
                SettingsIndicator::Battery,
            ],
            custom_buttons: Default::default(),
            keyboard_backlight_slider: Default::default(),
        }
    }
}

impl SettingsModuleConfig {
    fn validate(&mut self) {
        if self.max_volume == 0 || self.max_volume > 200 {
            warn!(
                "settings.max_volume ({}) out of range 1..=200, clamping to 100",
                self.max_volume
            );
            self.max_volume = 100;
        }
        if self.volume_step == 0 || self.volume_step > 50 {
            warn!(
                "settings.volume_step ({}) out of range 1..=50, clamping to 5",
                self.volume_step
            );
            self.volume_step = 5;
        }
    }
}

#[derive(Deserialize, Clone, Debug)]
pub struct SettingsCustomButton {
    pub name: String,
    pub icon: String,
    pub command: String,
    #[serde(default, deserialize_with = "empty_string_as_none")]
    pub status_command: Option<String>,
    pub tooltip: Option<String>,
}

#[derive(Deserialize, Copy, Clone, Default, PartialEq, Eq, Debug)]
pub enum MediaPlayerFormat {
    Icon,
    #[serde(alias = "Title")]
    Text,
    #[serde(alias = "IconAndTitle")]
    #[default]
    IconAndText,
    Cover,
    CoverAndText,
}

#[derive(Deserialize, Copy, Clone, PartialEq, Eq, Debug)]
pub enum MediaPlayerTextField {
    Artist,
    Title,
    Album,
}

#[derive(Deserialize, Copy, Clone, PartialEq, Eq, Debug)]
pub enum MediaPlayerVisualizer {
    Background,
    Before,
    After,
}

/// What a mouse button on the media player indicator does.
#[derive(Deserialize, Copy, Clone, Default, PartialEq, Eq, Debug)]
pub enum MediaPlayerButtonAction {
    /// Open the media player menu.
    Menu,
    Prev,
    PlayPause,
    Next,
    #[default]
    None,
}

/// What the scroll wheel on the media player indicator does. Separate from
/// [`MediaPlayerButtonAction`] because the click actions make no sense on a
/// wheel, and a wrong value should be rejected at parse time.
#[derive(Deserialize, Copy, Clone, Default, PartialEq, Eq, Debug)]
pub enum MediaPlayerScrollAction {
    /// Change the volume of the active player, in 5% steps.
    Volume,
    #[default]
    None,
}

#[derive(Deserialize, Copy, Clone, PartialEq, Eq, Debug)]
#[serde(default)]
pub struct MediaPlayerIndicatorControls {
    pub left: MediaPlayerButtonAction,
    pub middle: MediaPlayerButtonAction,
    pub right: MediaPlayerButtonAction,
    pub scroll: MediaPlayerScrollAction,
}

impl Default for MediaPlayerIndicatorControls {
    fn default() -> Self {
        Self {
            left: MediaPlayerButtonAction::Menu,
            middle: MediaPlayerButtonAction::None,
            right: MediaPlayerButtonAction::None,
            scroll: MediaPlayerScrollAction::None,
        }
    }
}

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct MediaPlayerModuleConfig {
    pub indicator_format: MediaPlayerFormat,
    pub indicator_fields: Vec<MediaPlayerTextField>,
    pub max_text_length: u32,
    pub indicator_visualizer: Option<MediaPlayerVisualizer>,
    pub menu_visualizer: bool,
    pub visualizer_framerate: u32,
    pub indicator_controls: MediaPlayerIndicatorControls,
}

impl Default for MediaPlayerModuleConfig {
    fn default() -> Self {
        MediaPlayerModuleConfig {
            indicator_format: MediaPlayerFormat::default(),
            indicator_fields: vec![MediaPlayerTextField::Artist, MediaPlayerTextField::Title],
            max_text_length: 100,
            indicator_visualizer: None,
            menu_visualizer: false,
            visualizer_framerate: Self::DEFAULT_VISUALIZER_FRAMERATE,
            indicator_controls: MediaPlayerIndicatorControls::default(),
        }
    }
}

impl MediaPlayerModuleConfig {
    const DEFAULT_VISUALIZER_FRAMERATE: u32 = 30;
    const MAX_VISUALIZER_FRAMERATE: u32 = 144;

    fn validate(&mut self) {
        let clamped = self
            .visualizer_framerate
            .clamp(1, Self::MAX_VISUALIZER_FRAMERATE);
        if clamped != self.visualizer_framerate {
            warn!(
                "MediaPlayerModuleConfig.visualizer_framerate is {}, setting to {clamped}",
                self.visualizer_framerate
            );
            self.visualizer_framerate = clamped;
        }
    }
}

fn hex_to_color(hex: HexColor) -> Color {
    Color::from_rgb8(hex.r, hex.g, hex.b)
}

fn hex_to_pair(hex: HexColor, text: Option<HexColor>, text_fallback: Color) -> palette::Pair {
    palette::Pair::new(
        hex_to_color(hex),
        text.map(hex_to_color).unwrap_or(text_fallback),
    )
}

#[derive(Deserialize, Clone, Copy, Debug)]
#[serde(untagged)]
pub enum AppearanceColor {
    Simple(HexColor),
    Complete {
        base: HexColor,
        strong: Option<HexColor>,
        weak: Option<HexColor>,
        text: Option<HexColor>,
    },
}

impl AppearanceColor {
    pub fn get_base(&self) -> Color {
        match self {
            AppearanceColor::Simple(color) => hex_to_color(*color),
            AppearanceColor::Complete { base, .. } => hex_to_color(*base),
        }
    }

    pub fn get_text(&self) -> Option<Color> {
        match self {
            AppearanceColor::Simple(_) => None,
            AppearanceColor::Complete { text, .. } => text.map(hex_to_color),
        }
    }

    pub fn get_weak_pair(&self, text_fallback: Color) -> Option<palette::Pair> {
        match self {
            AppearanceColor::Simple(_) => None,
            AppearanceColor::Complete { weak, text, .. } => {
                weak.map(|color| hex_to_pair(color, *text, text_fallback))
            }
        }
    }

    pub fn get_strong_pair(&self, text_fallback: Color) -> Option<palette::Pair> {
        match self {
            AppearanceColor::Simple(_) => None,
            AppearanceColor::Complete { strong, text, .. } => {
                strong.map(|color| hex_to_pair(color, *text, text_fallback))
            }
        }
    }
}

#[derive(Deserialize, Clone, Copy, Debug)]
#[serde(untagged)]
pub enum BackgroundAppearanceColor {
    Simple(HexColor),
    Complete {
        base: HexColor,
        weakest: Option<HexColor>,
        weaker: Option<HexColor>,
        weak: Option<HexColor>,
        neutral: Option<HexColor>,
        strong: Option<HexColor>,
        stronger: Option<HexColor>,
        strongest: Option<HexColor>,
        text: Option<HexColor>,
    },
}

impl BackgroundAppearanceColor {
    pub fn get_base(&self) -> Color {
        match self {
            BackgroundAppearanceColor::Simple(color) => hex_to_color(*color),
            BackgroundAppearanceColor::Complete { base, .. } => hex_to_color(*base),
        }
    }

    pub fn get_text(&self) -> Option<Color> {
        match self {
            BackgroundAppearanceColor::Simple(_) => None,
            BackgroundAppearanceColor::Complete { text, .. } => text.map(hex_to_color),
        }
    }

    pub fn get_pair(&self, level: BackgroundLevel, text_fallback: Color) -> Option<palette::Pair> {
        match self {
            BackgroundAppearanceColor::Simple(_) => None,
            BackgroundAppearanceColor::Complete {
                weakest,
                weaker,
                weak,
                neutral,
                strong,
                stronger,
                strongest,
                text,
                ..
            } => {
                let hex = match level {
                    BackgroundLevel::Weakest => *weakest,
                    BackgroundLevel::Weaker => *weaker,
                    BackgroundLevel::Weak => *weak,
                    BackgroundLevel::Neutral => *neutral,
                    BackgroundLevel::Strong => *strong,
                    BackgroundLevel::Stronger => *stronger,
                    BackgroundLevel::Strongest => *strongest,
                };
                hex.map(|h| hex_to_pair(h, *text, text_fallback))
            }
        }
    }
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum BackgroundLevel {
    Weakest,
    Weaker,
    Weak,
    Neutral,
    Strong,
    Stronger,
    Strongest,
}

#[derive(Deserialize, Default, Copy, Clone, Eq, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum BarSurface {
    #[default]
    Transparent,
    Solid,
}

#[derive(Deserialize, Default, Copy, Clone, Eq, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum RadiusSize {
    #[default]
    None,
    Sm,
    Md,
    Lg,
    Xl,
}

#[derive(Deserialize, Default, Copy, Clone, Eq, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum SpaceSize {
    #[default]
    None,
    Xxs,
    Xs,
    Sm,
    Md,
    Lg,
    Xl,
    Xxl,
}

#[derive(Deserialize, Copy, Clone, PartialEq, Debug)]
#[serde(untagged)]
pub enum MarginSize {
    SpaceSize(SpaceSize),
    Pixels(f32),
}

impl Default for MarginSize {
    fn default() -> Self {
        Self::SpaceSize(SpaceSize::default())
    }
}

/// Layer-shell accepts negative margins, which silently push the bar off
/// screen; a negative or non-finite length here is always a mistake.
fn is_valid_length(length: f32) -> bool {
    length.is_finite() && length >= 0.0
}

impl MarginSize {
    fn validate(&mut self, field: &str, edge: &str) {
        if let MarginSize::Pixels(pixels) = *self
            && !is_valid_length(pixels)
        {
            warn!("{field} {edge} ({pixels}) is not a valid length, using 0");
            *self = MarginSize::Pixels(0.0);
        }
    }
}

impl From<MarginSize> for f32 {
    fn from(value: MarginSize) -> Self {
        match value {
            MarginSize::SpaceSize(space_size) => Space::default().resolve(space_size),
            MarginSize::Pixels(pixels) => pixels,
        }
    }
}

impl From<MarginSize> for i32 {
    fn from(value: MarginSize) -> Self {
        match value {
            MarginSize::SpaceSize(space_size) => Space::default().resolve(space_size) as i32,
            MarginSize::Pixels(pixels) => pixels as i32,
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum CssShorthand<T> {
    One(T),
    Many(Vec<T>),
}

impl<T: Copy> CssShorthand<T> {
    fn expand<E: serde::de::Error>(self) -> Result<[T; 4], E> {
        let values = match self {
            CssShorthand::One(v) => return Ok([v, v, v, v]),
            CssShorthand::Many(v) => v,
        };
        match values.as_slice() {
            [a] => Ok([*a, *a, *a, *a]),
            [a, b] => Ok([*a, *b, *a, *b]),
            [a, b, c, d] => Ok([*a, *b, *c, *d]),
            _ => Err(E::custom("expected 1, 2 or 4 values (CSS shorthand)")),
        }
    }
}

/// Per-corner radius selection, deserialized with CSS `border-radius` shorthand:
/// 1 value = all corners, 2 = `[top-left+bottom-right, top-right+bottom-left]`,
/// 4 = `[top-left, top-right, bottom-right, bottom-left]`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct BarRadius {
    pub top_left: RadiusSize,
    pub top_right: RadiusSize,
    pub bottom_right: RadiusSize,
    pub bottom_left: RadiusSize,
}

impl<'de> Deserialize<'de> for BarRadius {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let [top_left, top_right, bottom_right, bottom_left] =
            CssShorthand::<RadiusSize>::deserialize(deserializer)?.expand()?;
        Ok(Self {
            top_left,
            top_right,
            bottom_right,
            bottom_left,
        })
    }
}

/// Per-edge margin selection, deserialized with CSS `margin` shorthand:
/// 1 value = all edges, 2 = `[vertical, horizontal]`, 4 = `[top, right, bottom, left]`.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct BarMargin {
    pub top: MarginSize,
    pub right: MarginSize,
    pub bottom: MarginSize,
    pub left: MarginSize,
}

impl<'de> Deserialize<'de> for BarMargin {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let [top, right, bottom, left] =
            CssShorthand::<MarginSize>::deserialize(deserializer)?.expand()?;
        Ok(Self {
            top,
            right,
            bottom,
            left,
        })
    }
}

impl BarMargin {
    fn validate(&mut self, field: &str) {
        self.top.validate(field, "top");
        self.right.validate(field, "right");
        self.bottom.validate(field, "bottom");
        self.left.validate(field, "left");
    }
}

impl From<BarMargin> for (i32, i32, i32, i32) {
    fn from(value: BarMargin) -> Self {
        (
            value.top.into(),
            value.right.into(),
            value.bottom.into(),
            value.left.into(),
        )
    }
}

/// Per-edge inner spacing, deserialized with the CSS `padding` shorthand:
/// 1 value = all edges, 2 = `[vertical, horizontal]`, 4 = `[top, right, bottom, left]`.
///
/// Unlike `margin` this stays inside the layer surface, so a solid bar keeps its
/// full-width background and the bar still receives input at the screen edge.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct BarPadding {
    pub top: MarginSize,
    pub right: MarginSize,
    pub bottom: MarginSize,
    pub left: MarginSize,
}

impl<'de> Deserialize<'de> for BarPadding {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let [top, right, bottom, left] =
            CssShorthand::<MarginSize>::deserialize(deserializer)?.expand()?;
        Ok(Self {
            top,
            right,
            bottom,
            left,
        })
    }
}

impl BarPadding {
    fn validate(&mut self, field: &str) {
        self.top.validate(field, "top");
        self.right.validate(field, "right");
        self.bottom.validate(field, "bottom");
        self.left.validate(field, "left");
    }
}

/// A palette entry, resolved from the surface's theme when drawing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaletteColor {
    Background(Option<BackgroundLevel>),
    Primary(Shade),
    Success(Shade),
    Warning(Shade),
    Danger(Shade),
    Text,
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Shade {
    #[serde(skip)]
    Base,
    Weak,
    Strong,
}

impl PaletteColor {
    fn parse<E: de::Error>(value: &str) -> Result<Self, E> {
        fn variant<'de, T: Deserialize<'de>, E: de::Error>(value: &'de str) -> Result<T, E> {
            T::deserialize(de::value::StrDeserializer::new(value))
        }
        let shade = |shade: Option<&str>| shade.map_or(Ok(Shade::Base), variant);

        let (name, variant_name) = match value.split_once('.') {
            Some((name, variant_name)) => (name, Some(variant_name)),
            None => (value, None),
        };
        Ok(match (name, variant_name) {
            ("background", level) => PaletteColor::Background(level.map(variant).transpose()?),
            ("primary", v) => PaletteColor::Primary(shade(v)?),
            ("success", v) => PaletteColor::Success(shade(v)?),
            ("warning", v) => PaletteColor::Warning(shade(v)?),
            ("danger", v) => PaletteColor::Danger(shade(v)?),
            ("text", None) => PaletteColor::Text,
            _ => return Err(E::custom(format!("unknown palette color `{value}`"))),
        })
    }
}

/// A hex color (`#RRGGBB`) or a reference to the palette (`primary`, `background.strong`, ...).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorRef {
    Hex(HexColor),
    Palette(PaletteColor),
}

impl ColorRef {
    pub fn color(&self, theme: &iced::Theme) -> Color {
        let palette = theme.extended_palette();
        let pick =
            |shade: &Shade, base: palette::Pair, weak: palette::Pair, strong: palette::Pair| {
                match shade {
                    Shade::Base => base.color,
                    Shade::Weak => weak.color,
                    Shade::Strong => strong.color,
                }
            };

        match self {
            ColorRef::Hex(hex) => hex_to_color(*hex),
            ColorRef::Palette(color) => match color {
                PaletteColor::Background(level) => {
                    let background = &palette.background;
                    match level {
                        None => background.base.color,
                        Some(BackgroundLevel::Weakest) => background.weakest.color,
                        Some(BackgroundLevel::Weaker) => background.weaker.color,
                        Some(BackgroundLevel::Weak) => background.weak.color,
                        Some(BackgroundLevel::Neutral) => background.neutral.color,
                        Some(BackgroundLevel::Strong) => background.strong.color,
                        Some(BackgroundLevel::Stronger) => background.stronger.color,
                        Some(BackgroundLevel::Strongest) => background.strongest.color,
                    }
                }
                PaletteColor::Primary(shade) => {
                    let p = &palette.primary;
                    pick(shade, p.base, p.weak, p.strong)
                }
                PaletteColor::Success(shade) => {
                    let p = &palette.success;
                    pick(shade, p.base, p.weak, p.strong)
                }
                PaletteColor::Warning(shade) => {
                    let p = &palette.warning;
                    pick(shade, p.base, p.weak, p.strong)
                }
                PaletteColor::Danger(shade) => {
                    let p = &palette.danger;
                    pick(shade, p.base, p.weak, p.strong)
                }
                PaletteColor::Text => theme.palette().text,
            },
        }
    }
}

impl<'de> Deserialize<'de> for ColorRef {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        if value.starts_with('#') {
            HexColor::parse(&value)
                .map(ColorRef::Hex)
                .map_err(de::Error::custom)
        } else {
            PaletteColor::parse(&value).map(ColorRef::Palette)
        }
    }
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(default)]
pub struct Border {
    pub width: f32,
    pub color: ColorRef,
}

impl Default for Border {
    fn default() -> Self {
        Self {
            width: 0.0,
            color: ColorRef::Palette(PaletteColor::Background(Some(BackgroundLevel::Strong))),
        }
    }
}

impl Border {
    fn validate(&mut self, field: &str) {
        if !is_valid_length(self.width) {
            warn!(
                "{field}.width ({}) is not a valid length, using 0",
                self.width
            );
            self.width = 0.0;
        }
    }
}

#[derive(Deserialize, Copy, Clone, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum FontSizeScale {
    Xxs,
    Xs,
    Sm,
    Md,
    Lg,
    Xl,
    Xxl,
}

/// `appearance.modules.default`: the style of every module island.
#[derive(Deserialize, Clone, Copy, Debug, Default, PartialEq)]
pub struct ModuleDefaultStyle {
    pub radius: Option<BarRadius>,
    pub padding: Option<BarPadding>,
    pub border: Option<Border>,
    pub background: Option<ColorRef>,
}

/// `appearance.modules.group`: the style of the islands of module groups.
#[derive(Deserialize, Clone, Copy, Debug, Default, PartialEq)]
pub struct GroupStyle {
    pub radius: Option<BarRadius>,
    pub padding: Option<BarPadding>,
    pub border: Option<Border>,
    pub background: Option<ColorRef>,
    pub spacing: Option<MarginSize>,
}

/// `appearance.modules.<module>`: per-module overrides.
#[derive(Deserialize, Clone, Copy, Debug, Default, PartialEq)]
pub struct ModuleStyle {
    pub radius: Option<BarRadius>,
    pub padding: Option<BarPadding>,
    pub border: Option<Border>,
    pub background: Option<ColorRef>,
    pub spacing: Option<MarginSize>,
    pub text_color: Option<ColorRef>,
    pub font_size: Option<FontSizeScale>,
}

/// The `[appearance.modules]` table: the reserved `default` and `group` keys,
/// builtin modules by their section name (`system_info`), and custom modules
/// under `custom` by their `name`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModulesAppearance {
    pub default: ModuleDefaultStyle,
    pub group: GroupStyle,
    pub overrides: HashMap<ModuleName, ModuleStyle>,
}

impl<'de> Deserialize<'de> for ModulesAppearance {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ModulesAppearanceVisitor;

        impl<'de> Visitor<'de> for ModulesAppearanceVisitor {
            type Value = ModulesAppearance;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a table of module styles")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                let mut modules = ModulesAppearance::default();
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "default" => modules.default = map.next_value()?,
                        "group" => modules.group = map.next_value()?,
                        "custom" => {
                            let custom: HashMap<String, ModuleStyle> = map.next_value()?;
                            modules.overrides.extend(
                                custom
                                    .into_iter()
                                    .map(|(name, style)| (ModuleName::Custom(name), style)),
                            );
                        }
                        key => {
                            let name = ModuleName::from_section(key)
                                .ok_or_else(|| de::Error::custom(unknown_module(key)))?;
                            modules.overrides.insert(name, map.next_value()?);
                        }
                    }
                }
                Ok(modules)
            }
        }

        deserializer.deserialize_map(ModulesAppearanceVisitor)
    }
}

impl ModulesAppearance {
    fn validate(&mut self, custom_modules: &[CustomModuleDef]) {
        let default = &mut self.default;
        validate_style(
            "appearance.modules.default",
            &mut default.border,
            &mut default.padding,
            None,
        );
        let group = &mut self.group;
        validate_style(
            "appearance.modules.group",
            &mut group.border,
            &mut group.padding,
            group.spacing.as_mut(),
        );
        for (name, style) in &mut self.overrides {
            validate_style(
                &format!("appearance.modules.{}", name.style_key()),
                &mut style.border,
                &mut style.padding,
                style.spacing.as_mut(),
            );
        }

        for name in self.overrides.keys() {
            if let ModuleName::Custom(name) = name
                && !custom_modules.iter().any(|module| module.name == *name)
            {
                warn!(
                    "[appearance.modules.custom.{name}] doesn't match any [[CustomModule]], its style is unused"
                );
            }
        }
    }
}

fn unknown_module(key: &str) -> String {
    match BUILTIN_MODULES.iter().find(|(layout, _, _)| *layout == key) {
        Some((_, section, _)) => {
            format!("unknown module `{key}` in [appearance.modules], use `{section}`")
        }
        None => format!(
            "unknown module `{key}` in [appearance.modules], expected a builtin module like `system_info`, or `custom.{key}` for a custom module"
        ),
    }
}

fn validate_style(
    field: &str,
    border: &mut Option<Border>,
    padding: &mut Option<BarPadding>,
    spacing: Option<&mut MarginSize>,
) {
    if let Some(border) = border {
        border.validate(&format!("{field}.border"));
    }
    if let Some(padding) = padding {
        padding.validate(&format!("{field}.padding"));
    }
    if let Some(spacing) = spacing {
        spacing.validate(field, "spacing");
    }
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(default)]
pub struct BarAppearance {
    pub surface: BarSurface,
    pub radius: BarRadius,
    pub margin: BarMargin,
    pub padding: BarPadding,
    pub border: Border,
}

impl Default for BarAppearance {
    fn default() -> Self {
        let xxs = MarginSize::SpaceSize(SpaceSize::Xxs);
        Self {
            surface: BarSurface::default(),
            radius: BarRadius::default(),
            margin: BarMargin::default(),
            padding: BarPadding {
                top: xxs,
                right: xxs,
                bottom: xxs,
                left: xxs,
            },
            border: Border::default(),
        }
    }
}

#[derive(Deserialize, Default, Clone, Copy, Debug)]
#[serde(default)]
pub struct MenuAppearance {
    pub backdrop: f32,
}

/// A layer-shell surface. Each one is drawn with its own theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    Bar,
    Menu,
    Osd,
    Notifications,
}

impl Surface {
    pub const ALL: [Surface; 4] = [
        Surface::Bar,
        Surface::Menu,
        Surface::Osd,
        Surface::Notifications,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Opacity {
    default: f32,
    bar: Option<f32>,
    menu: Option<f32>,
    osd: Option<f32>,
    notifications: Option<f32>,
}

impl Opacity {
    pub fn get(&self, surface: Surface) -> f32 {
        match surface {
            Surface::Bar => self.bar,
            Surface::Menu => self.menu,
            Surface::Osd => self.osd,
            Surface::Notifications => self.notifications,
        }
        .unwrap_or(self.default)
    }
}

impl Default for Opacity {
    fn default() -> Self {
        Self {
            default: 1.0,
            bar: None,
            menu: None,
            osd: None,
            notifications: None,
        }
    }
}

impl<'de> Deserialize<'de> for Opacity {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct OpacityVisitor;

        impl<'de> Visitor<'de> for OpacityVisitor {
            type Value = Opacity;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str(
                    "a number between 0.0 and 1.0, or a table with `default` and per-surface overrides",
                )
            }

            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Opacity, E> {
                Ok(Opacity {
                    default: check_opacity(v).map_err(E::custom)?,
                    ..Opacity::default()
                })
            }

            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Opacity, E> {
                self.visit_f64(v as f64)
            }

            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Opacity, E> {
                self.visit_f64(v as f64)
            }

            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Opacity, M::Error> {
                #[derive(Deserialize)]
                struct Table {
                    default: Option<f64>,
                    bar: Option<f64>,
                    menu: Option<f64>,
                    osd: Option<f64>,
                    notifications: Option<f64>,
                }

                let table = Table::deserialize(de::value::MapAccessDeserializer::new(map))?;
                let check =
                    |v: Option<f64>| v.map(check_opacity).transpose().map_err(de::Error::custom);

                Ok(Opacity {
                    default: check(table.default)?.unwrap_or(1.0),
                    bar: check(table.bar)?,
                    menu: check(table.menu)?,
                    osd: check(table.osd)?,
                    notifications: check(table.notifications)?,
                })
            }
        }

        deserializer.deserialize_any(OpacityVisitor)
    }
}

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Appearance {
    pub font_name: Option<String>,
    pub font_weight: FontWeight,
    #[serde(deserialize_with = "scale_factor_deserializer")]
    pub scale_factor: f64,
    pub opacity: Opacity,
    pub bar: BarAppearance,
    pub menu: MenuAppearance,
    pub modules: ModulesAppearance,
    pub background_color: BackgroundAppearanceColor,
    pub primary_color: AppearanceColor,
    pub success_color: AppearanceColor,
    pub warning_color: AppearanceColor,
    pub danger_color: AppearanceColor,
    pub text_color: AppearanceColor,
    pub workspace_colors: Vec<AppearanceColor>,
    pub special_workspace_colors: Option<Vec<AppearanceColor>>,
    /// Blur the wallpaper behind ashell's translucent surfaces via
    /// `ext-background-effect-v1`. No-op where the protocol is unsupported.
    pub blur: BlurMode,
}

/// Weight of the face picked from `font_name`.
#[derive(Deserialize, Default, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum FontWeight {
    Thin,
    ExtraLight,
    Light,
    #[default]
    Normal,
    Medium,
    SemiBold,
    Bold,
    ExtraBold,
    Black,
}

impl FontWeight {
    /// The CSS / OpenType numeric weight.
    pub fn value(self) -> u16 {
        match self {
            Self::Thin => 100,
            Self::ExtraLight => 200,
            Self::Light => 300,
            Self::Normal => 400,
            Self::Medium => 500,
            Self::SemiBold => 600,
            Self::Bold => 700,
            Self::ExtraBold => 800,
            Self::Black => 900,
        }
    }
}

/// When to ask the compositor for background blur.
#[derive(Deserialize, Default, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum BlurMode {
    /// Blur when `opacity < 1`; blurring an opaque surface would not show.
    #[default]
    Auto,
    /// Always ask, even at full opacity.
    Always,
    /// Never ask.
    Never,
}

impl BlurMode {
    pub fn enabled(self, opacity: f32) -> bool {
        match self {
            Self::Auto => opacity < 1.0,
            Self::Always => true,
            Self::Never => false,
        }
    }
}

static PRIMARY: HexColor = HexColor::rgb(122, 162, 247);

fn scale_factor_deserializer<'de, D>(deserializer: D) -> Result<f64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = f64::deserialize(deserializer)?;

    if !v.is_finite() {
        return Err(serde::de::Error::custom("Scale factor must be finite"));
    }

    if v <= 0.0 {
        return Err(serde::de::Error::custom(
            "Scale factor must be greater than 0.0",
        ));
    }

    if v > 2.0 {
        return Err(serde::de::Error::custom(
            "Scale factor cannot be greater than 2.0",
        ));
    }

    Ok(v)
}

fn check_opacity(v: f64) -> Result<f32, &'static str> {
    if !v.is_finite() {
        return Err("Opacity must be finite");
    }

    if v < 0.0 {
        return Err("Opacity cannot be negative");
    }

    if v > 1.0 {
        return Err("Opacity cannot be greater than 1.0");
    }

    Ok(v as f32)
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            font_name: None,
            font_weight: FontWeight::default(),
            scale_factor: 1.0,
            opacity: Opacity::default(),
            bar: BarAppearance::default(),
            menu: MenuAppearance::default(),
            modules: ModulesAppearance::default(),
            background_color: BackgroundAppearanceColor::Complete {
                base: HexColor::rgb(26, 27, 38),
                weakest: None,
                weaker: None,
                weak: Some(HexColor::rgb(36, 39, 58)),
                neutral: None,
                strong: Some(HexColor::rgb(65, 72, 104)),
                stronger: None,
                strongest: None,
                text: None,
            },
            primary_color: AppearanceColor::Simple(PRIMARY),
            success_color: AppearanceColor::Simple(HexColor::rgb(158, 206, 106)),
            warning_color: AppearanceColor::Simple(HexColor::rgb(224, 175, 104)),
            danger_color: AppearanceColor::Simple(HexColor::rgb(247, 118, 142)),
            text_color: AppearanceColor::Simple(HexColor::rgb(169, 177, 214)),
            workspace_colors: vec![
                AppearanceColor::Simple(PRIMARY),
                AppearanceColor::Simple(HexColor::rgb(158, 206, 106)),
            ],
            special_workspace_colors: None,
            blur: BlurMode::default(),
        }
    }
}

#[derive(Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Position {
    #[default]
    Top,
    Bottom,
}

#[derive(Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Layer {
    #[default]
    Bottom,
    Top,
    Overlay,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ModuleName {
    Updates,
    Workspaces,
    WindowTitle,
    Minimap,
    SystemInfo,
    KeyboardLayout,
    KeyboardSubmap,
    KeyboardLocks,
    Tray,
    Tempo,
    Privacy,
    Settings,
    MediaPlayer,
    Custom(String),
    Notifications,
}

/// Each builtin module's layout name and its snake_case name, used for its
/// settings section and its `[appearance.modules]` key.
const BUILTIN_MODULES: [(&str, &str, ModuleName); 14] = [
    ("Updates", "updates", ModuleName::Updates),
    ("Workspaces", "workspaces", ModuleName::Workspaces),
    ("WindowTitle", "window_title", ModuleName::WindowTitle),
    ("Minimap", "minimap", ModuleName::Minimap),
    ("SystemInfo", "system_info", ModuleName::SystemInfo),
    (
        "KeyboardLayout",
        "keyboard_layout",
        ModuleName::KeyboardLayout,
    ),
    (
        "KeyboardSubmap",
        "keyboard_submap",
        ModuleName::KeyboardSubmap,
    ),
    ("KeyboardLocks", "keyboard_locks", ModuleName::KeyboardLocks),
    ("Tray", "tray", ModuleName::Tray),
    ("Notifications", "notifications", ModuleName::Notifications),
    ("Tempo", "tempo", ModuleName::Tempo),
    ("Privacy", "privacy", ModuleName::Privacy),
    ("Settings", "settings", ModuleName::Settings),
    ("MediaPlayer", "media_player", ModuleName::MediaPlayer),
];

impl ModuleName {
    fn builtin(&self) -> Option<&'static (&'static str, &'static str, ModuleName)> {
        BUILTIN_MODULES.iter().find(|(_, _, module)| module == self)
    }

    fn from_section(section: &str) -> Option<Self> {
        BUILTIN_MODULES
            .iter()
            .find(|(_, name, _)| *name == section)
            .map(|(_, _, module)| module.clone())
    }

    /// The key of the module's table in `[appearance.modules]`.
    fn style_key(&self) -> String {
        match self {
            ModuleName::Custom(name) => format!("custom.{name}"),
            builtin => builtin
                .builtin()
                .expect("every builtin module has a name")
                .1
                .to_owned(),
        }
    }
}

impl std::fmt::Display for ModuleName {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let name = match self {
            ModuleName::Custom(name) => name,
            builtin => {
                builtin
                    .builtin()
                    .expect("every builtin module has a name")
                    .0
            }
        };
        f.write_str(name)
    }
}

impl<'de> Deserialize<'de> for ModuleName {
    fn deserialize<D>(deserializer: D) -> Result<ModuleName, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct ModuleNameVisitor;
        impl Visitor<'_> for ModuleNameVisitor {
            type Value = ModuleName;
            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a string representing a ModuleName")
            }
            fn visit_str<E>(self, value: &str) -> Result<ModuleName, E>
            where
                E: serde::de::Error,
            {
                Ok(BUILTIN_MODULES
                    .iter()
                    .find(|(name, _, _)| *name == value)
                    .map_or_else(
                        || ModuleName::Custom(value.to_string()),
                        |(_, _, module)| module.clone(),
                    ))
            }
        }
        deserializer.deserialize_str(ModuleNameVisitor)
    }
}

#[derive(Deserialize, Clone, Debug)]
#[serde(untagged)]
pub enum ModuleDef {
    Single(ModuleName),
    Group(Vec<ModuleName>),
}

#[derive(Deserialize, Clone, Debug)]
pub struct Modules {
    #[serde(default)]
    pub left: Vec<ModuleDef>,
    #[serde(default)]
    pub center: Vec<ModuleDef>,
    #[serde(default)]
    pub right: Vec<ModuleDef>,
}

impl ModuleDef {
    pub fn contains(&self, target: &ModuleName) -> bool {
        match self {
            ModuleDef::Single(m) => m == target,
            ModuleDef::Group(ms) => ms.contains(target),
        }
    }
}

impl Modules {
    pub fn contains(&self, target: &ModuleName) -> bool {
        self.left
            .iter()
            .chain(&self.center)
            .chain(&self.right)
            .any(|def| def.contains(target))
    }
}

impl Default for Modules {
    fn default() -> Self {
        Self {
            left: vec![ModuleDef::Single(ModuleName::Workspaces)],
            center: vec![ModuleDef::Single(ModuleName::WindowTitle)],
            right: vec![ModuleDef::Group(vec![
                ModuleName::Tempo,
                ModuleName::Privacy,
                ModuleName::Settings,
            ])],
        }
    }
}

#[derive(Deserialize, Clone, Default, Debug, PartialEq, Eq)]
pub enum Outputs {
    #[default]
    All,
    Active,
    #[serde(deserialize_with = "non_empty")]
    Targets(Vec<String>),
}

fn non_empty<'de, D, T>(d: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    let vec = <Vec<T>>::deserialize(d)?;
    if vec.is_empty() {
        use serde::de::Error;

        Err(D::Error::custom("need non-empty"))
    } else {
        Ok(vec)
    }
}

fn empty_string_as_none<'de, D>(d: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Option::<String>::deserialize(d)?
        .and_then(|value| (!value.trim().is_empty()).then_some(value)))
}

/// Newtype wrapper around `Regex`to be deserializable and usable as a hashmap key
#[serde_as]
#[derive(Debug, Clone, Deserialize)]
#[serde(transparent)]
pub struct RegexCfg(#[serde_as(as = "DisplayFromStr")] pub Regex);

impl PartialEq for RegexCfg {
    fn eq(&self, other: &Self) -> bool {
        self.0.as_str() == other.0.as_str()
    }
}
impl Eq for RegexCfg {}

impl std::hash::Hash for RegexCfg {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        // hash the raw pattern string
        self.0.as_str().hash(state);
    }
}

impl Deref for RegexCfg {
    type Target = Regex;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[derive(Deserialize, Copy, Clone, Default, PartialEq, Eq, Debug)]
pub enum CustomModuleType {
    #[default]
    Button,
    Text,
}

#[serde_as]
#[derive(Deserialize, Clone, Debug)]
pub struct CustomModuleDef {
    pub name: String,
    #[serde(default, deserialize_with = "empty_string_as_none")]
    pub command: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,

    /// yields json lines containing text, alt, (optionally tooltip)
    #[serde(default, deserialize_with = "empty_string_as_none")]
    pub listen_cmd: Option<String>,
    /// map of regex -> icon
    pub icons: Option<HashMap<RegexCfg, String>>,
    /// regex to show alert
    pub alert: Option<RegexCfg>,
    /// Display type: Button (clickable) or Text (display only)
    #[serde(default)]
    pub r#type: CustomModuleType,
    /// command to run on right-click
    #[serde(default, deserialize_with = "empty_string_as_none")]
    pub on_right_click: Option<String>,
    /// command to run on middle-click
    #[serde(default, deserialize_with = "empty_string_as_none")]
    pub on_middle_click: Option<String>,
    /// command to run on scroll up
    #[serde(default, deserialize_with = "empty_string_as_none")]
    pub on_scroll_up: Option<String>,
    /// command to run on scroll down
    #[serde(default, deserialize_with = "empty_string_as_none")]
    pub on_scroll_down: Option<String>,
    // .. appearance etc
}

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct OsdConfig {
    pub enabled: bool,
    pub timeout: u64,
    pub show_volume_percentage: bool,
    pub show_brightness_percentage: bool,
}

impl Default for OsdConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            timeout: 1500,
            show_volume_percentage: false,
            show_brightness_percentage: false,
        }
    }
}

/// Parses just the `[logging]` table, before the logger exists: no `log::*`
/// here, problems go to `stderr`.
pub fn read_logging_config(path: Option<&PathBuf>) -> LoggingConfig {
    #[derive(Deserialize)]
    struct LoggingConfigWrapper {
        #[serde(default)]
        logging: LoggingConfig,
    }

    let config_path = match resolve_config_path(path.map(PathBuf::as_path)) {
        Ok(p) => p,
        Err(e) => {
            eprintln!(
                "ashell: warning: cannot expand the config path: {e}, using the default logging setup"
            );
            return LoggingConfig::default();
        }
    };

    let content = match std::fs::read_to_string(&config_path) {
        Ok(c) => c,
        Err(e) => {
            if e.kind() != std::io::ErrorKind::NotFound {
                eprintln!(
                    "ashell: warning: cannot read {}: {e}, using the default logging setup",
                    config_path.display()
                );
            }
            return LoggingConfig::default();
        }
    };

    match toml::from_str::<LoggingConfigWrapper>(&content) {
        Ok(wrapper) => wrapper.logging,
        Err(_) => {
            // read_config reports the full parse error; this is only a hint,
            // and a syntax error in the file also lands here.
            eprintln!(
                "ashell: warning: cannot read the logging configuration from {}, using the default logging setup",
                config_path.display()
            );
            LoggingConfig::default()
        }
    }
}

fn resolve_config_path(path: Option<&Path>) -> Result<PathBuf, Box<dyn Error + Send>> {
    expand_path(match path {
        Some(p) => p.to_path_buf(),
        None => PathBuf::from(DEFAULT_CONFIG_FILE_PATH),
    })
}

/// Resolve the path in the caller's environment, so the daemon receives an
/// absolute path whatever its own working directory is.
pub fn resolve_config_arg(s: &str) -> Result<PathBuf, String> {
    let expanded = shellexpand::full(s).map_err(|e| e.to_string())?;
    std::env::current_dir()
        .map_err(|e| e.to_string())?
        .join(expanded.as_ref())
        .canonicalize()
        .map_err(|e| format!("invalid config file {s}: {e}"))
}

pub fn get_config(path: Option<&PathBuf>) -> Result<(Config, PathBuf), Box<dyn Error + Send>> {
    let explicit = path.is_some();
    let expanded = resolve_config_path(path.map(|p| p.as_path()))?;

    if explicit {
        info!("Config path provided {expanded:?}");

        if !expanded.exists() {
            return Err(Box::new(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("Config file does not exist: {}", expanded.display()),
            )));
        }
    } else {
        // DEFAULT_CONFIG_FILE_PATH has a parent and shellexpand never strips components.
        let parent = expanded.parent().ok_or_else(|| {
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Failed to get default config parent directory",
            )) as Box<dyn Error + Send>
        })?;

        if !parent.exists() {
            std::fs::create_dir_all(parent)
                .map_err(|err| Box::new(err) as Box<dyn Error + Send>)?;
        }
    }

    // No default-path file yet is a first run, not an error; an explicit path
    // or an existing file must parse, so a broken config fails loudly (main
    // exits on Err) instead of silently running the defaults.
    if !explicit && !expanded.exists() {
        return Ok((Config::default(), expanded));
    }

    Ok((read_config(&expanded)?, expanded))
}

fn expand_path(path: PathBuf) -> Result<PathBuf, Box<dyn Error + Send>> {
    let str_path = path.to_string_lossy();
    let expanded =
        shellexpand::full(&str_path).map_err(|e| Box::new(e) as Box<dyn Error + Send>)?;

    Ok(PathBuf::from(expanded.to_string()))
}

pub fn read_config(path: &Path) -> Result<Config, Box<dyn Error + Send>> {
    let content =
        std::fs::read_to_string(path).map_err(|e| Box::new(e) as Box<dyn Error + Send>)?;

    info!("Decoding config file {path:?}");

    parse_config(&content).map_err(|e| {
        // Both syntax and type/value errors end up here, so report them in one
        // place instead of only covering the serde_ignored match.
        let msg = format!("Failed to parse config file {}: {e}", path.display());
        warn!("{msg}");
        eprintln!("ashell: error: {msg}");
        Box::new(e) as Box<dyn Error + Send>
    })
}

fn parse_config(content: &str) -> Result<Config, toml::de::Error> {
    let de = toml::Deserializer::parse(content)?;
    let mut unknown_fields = Vec::new();
    let mut config: Config = serde_ignored::deserialize(de, |path| {
        unknown_fields.push(path.to_string());
    })?;

    for field in &unknown_fields {
        let msg = format!("Unknown configuration field ignored: {field}");
        warn!("{msg}");
        eprintln!("ashell: warning: {msg}");
    }

    info!("Config file loaded successfully");
    config.validate();
    Ok(config)
}

enum Event {
    Changed,
    Removed,
}

pub fn subscription(path: &Path) -> Subscription<Message> {
    let path = path.to_path_buf();

    Subscription::run_with(path, |path| {
        let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.clone());
        channel(100, async move |mut output| {
            match (path.parent(), path.file_name(), Inotify::init()) {
                (Some(folder), Some(file_name), Ok(inotify)) => {
                    debug!("Watching config file at {path:?}");

                    let res = inotify.watches().add(
                        folder,
                        WatchMask::CREATE | WatchMask::DELETE | WatchMask::MOVE | WatchMask::MODIFY,
                    );

                    if let Err(e) = res {
                        error!("Failed to add watch for {folder:?}: {e}");
                        return;
                    }

                    let buffer = [0; 1024];
                    let stream = inotify.into_event_stream(buffer);

                    if let Ok(stream) = stream {
                        let mut stream = stream.ready_chunks(10);

                        debug!("Starting config file watch loop");

                        loop {
                            let Some(events) = stream.next().await else {
                                error!("inotify event stream ended, config hot-reload disabled");
                                return;
                            };

                            debug!("Received inotify events: {events:?}");

                            let mut file_event = None;

                            for event in events {
                                debug!("Event: {event:?}");
                                match event {
                                    Ok(inotify::Event {
                                        name: Some(name),
                                        mask: EventMask::DELETE | EventMask::MOVED_FROM,
                                        ..
                                    }) if file_name == name => {
                                        debug!("File deleted or moved");
                                        file_event = Some(Event::Removed);
                                    }
                                    Ok(inotify::Event {
                                        name: Some(name),
                                        mask:
                                            EventMask::CREATE | EventMask::MODIFY | EventMask::MOVED_TO,
                                        ..
                                    }) if file_name == name => {
                                        debug!("File created or moved");

                                        file_event = Some(Event::Changed);
                                    }
                                    _ => {
                                        debug!("Ignoring event");
                                    }
                                }
                            }

                            match file_event {
                                Some(Event::Changed) => {
                                    // Writers often flush in several chunks; wait
                                    // briefly so we don't read a half-written file.
                                    sleep(Duration::from_millis(150)).await;
                                    info!("Reload config file");

                                    let path_clone = path.clone();
                                    let new_config = tokio::task::spawn_blocking(move || {
                                        read_config(&path_clone).unwrap_or_default()
                                    })
                                    .await
                                    .unwrap_or_default();

                                    let _ = output
                                        .send(Message::ConfigChanged(Box::new(new_config)))
                                        .await;
                                }
                                Some(Event::Removed) => {
                                    // wait and double check if the file is really gone
                                    sleep(Duration::from_millis(500)).await;

                                    if !path.exists() {
                                        info!("Config file removed");
                                        let _ = output
                                            .send(Message::ConfigChanged(Box::default()))
                                            .await;
                                    }
                                }
                                None => {
                                    debug!("No relevant file event detected.");
                                }
                            }
                        }
                    } else {
                        error!("Failed to create inotify event stream");
                    }
                }
                (None, _, _) => {
                    error!(
                        "Config file path does not have a parent directory, cannot watch for changes"
                    );
                }
                (_, None, _) => {
                    error!("Config file path does not have a file name, cannot watch for changes");
                }
                (_, _, Err(e)) => {
                    error!("Failed to initialize inotify: {e}");
                }
            }
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(toml: &str) -> Result<Config, toml::de::Error> {
        toml::from_str(toml).map(|mut config: Config| {
            config.validate();
            config
        })
    }

    fn ignored_fields(toml: &str) -> Vec<String> {
        let mut ignored = Vec::new();
        let _: Config =
            serde_ignored::deserialize(toml::Deserializer::parse(toml).unwrap(), |path| {
                ignored.push(path.to_string())
            })
            .unwrap();
        ignored
    }

    const BACKGROUND_STRONG: ColorRef =
        ColorRef::Palette(PaletteColor::Background(Some(BackgroundLevel::Strong)));

    #[test]
    fn style_defaults_keep_current_look() {
        let appearance = parse("").unwrap().appearance;
        assert_eq!(appearance.bar.border.width, 0.0);
        assert_eq!(appearance.bar.border.color, BACKGROUND_STRONG);
        assert_eq!(appearance.modules, ModulesAppearance::default());
    }

    #[test]
    fn network_backend_defaults_to_auto_and_parses_disabled() {
        assert_eq!(
            parse("").unwrap().settings.network_backend,
            NetworkBackend::Auto
        );
        assert_eq!(
            parse("[settings]\nnetwork_backend = \"disabled\"")
                .unwrap()
                .settings
                .network_backend,
            NetworkBackend::Disabled
        );
    }

    #[test]
    fn updates_format_defaults_to_lines_and_parses_json() {
        let updates = |extra: &str| {
            parse(&format!(
                "[updates]\ncheck_cmd = \"true\"\nupdate_cmd = \"true\"\n{extra}"
            ))
            .unwrap()
            .updates
            .unwrap()
            .format
        };

        assert_eq!(updates(""), UpdatesFormat::Lines);
        assert_eq!(updates("format = \"json\""), UpdatesFormat::Json);
        assert!(
            parse("[updates]\ncheck_cmd = \"true\"\nupdate_cmd = \"true\"\nformat = \"xml\"")
                .is_err()
        );
    }

    #[test]
    fn parses_issue_example() {
        let modules = parse(
            r##"
            [appearance.bar]
            border = { width = 1, color = "background.strong" }

            [appearance.modules.default]
            radius = "lg"
            padding = "none"
            border = { width = 1, color = "background.strong" }
            background = "background"

            [appearance.modules.group]
            radius = "md"
            padding = "xxs"
            border = { width = 1, color = "primary" }
            background = "background.weak"
            spacing = "xs"

            [appearance.modules.system_info]
            spacing = "xs"
            radius = "md"
            border = { width = 1, color = "#414868" }
            text_color = "primary"

            [appearance.modules.workspaces]
            font_size = "sm"

            [appearance.modules.custom.my_custom_module]
            font_size = "lg"
            "##,
        )
        .unwrap()
        .appearance
        .modules;

        assert_eq!(
            modules.default.background,
            Some(ColorRef::Palette(PaletteColor::Background(None)))
        );
        assert_eq!(
            modules.group.border.unwrap().color,
            ColorRef::Palette(PaletteColor::Primary(Shade::Base))
        );
        assert_eq!(
            modules.group.spacing,
            Some(MarginSize::SpaceSize(SpaceSize::Xs))
        );

        let system_info = modules.overrides[&ModuleName::SystemInfo];
        assert_eq!(
            system_info.border.unwrap().color,
            ColorRef::Hex(HexColor::rgb(0x41, 0x48, 0x68))
        );
        assert_eq!(
            system_info.text_color,
            Some(ColorRef::Palette(PaletteColor::Primary(Shade::Base)))
        );
        assert_eq!(system_info.font_size, None);

        assert_eq!(
            modules.overrides[&ModuleName::Workspaces].font_size,
            Some(FontSizeScale::Sm)
        );
        assert_eq!(
            modules.overrides[&ModuleName::Custom("my_custom_module".into())].font_size,
            Some(FontSizeScale::Lg)
        );
    }

    #[test]
    fn border_fields_default_individually() {
        let bar = parse("[appearance.bar]\nborder = { width = 2 }")
            .unwrap()
            .appearance
            .bar;
        assert_eq!(bar.border.width, 2.0);
        assert_eq!(bar.border.color, BACKGROUND_STRONG);
    }

    #[test]
    fn negative_border_width_falls_back_to_zero() {
        let modules = parse("[appearance.modules.default]\nborder = { width = -1 }")
            .unwrap()
            .appearance
            .modules;
        assert_eq!(modules.default.border.unwrap().width, 0.0);
    }

    #[test]
    fn parses_palette_references() {
        use PaletteColor::*;
        let cases = [
            ("background", Background(None)),
            (
                "background.weakest",
                Background(Some(BackgroundLevel::Weakest)),
            ),
            (
                "background.neutral",
                Background(Some(BackgroundLevel::Neutral)),
            ),
            (
                "background.strongest",
                Background(Some(BackgroundLevel::Strongest)),
            ),
            ("primary.weak", Primary(Shade::Weak)),
            ("success", Success(Shade::Base)),
            ("warning.strong", Warning(Shade::Strong)),
            ("danger.weak", Danger(Shade::Weak)),
            ("text", Text),
        ];
        for (name, expected) in cases {
            assert_eq!(
                PaletteColor::parse::<de::value::Error>(name),
                Ok(expected),
                "{name}"
            );
        }
    }

    #[test]
    fn rejects_unknown_colors() {
        for color in [
            "accent",
            "primary.base",
            "primary.strongest",
            "background.base",
            "text.weak",
            "#zzzzzz",
        ] {
            let toml = format!("[appearance.modules.default]\nbackground = \"{color}\"");
            assert!(parse(&toml).is_err(), "{color} should be rejected");
        }
    }

    #[test]
    fn rejects_unknown_font_size() {
        assert!(parse("[appearance.modules.tray]\nfont_size = \"huge\"").is_err());
    }

    #[test]
    fn module_overrides_use_section_names() {
        let error = |toml: &str| parse(toml).unwrap_err().message().to_owned();

        assert_eq!(
            error("[appearance.modules.SystemInfo]"),
            "unknown module `SystemInfo` in [appearance.modules], use `system_info`"
        );
        assert!(error("[appearance.modules.my_module]").contains("`custom.my_module`"));
    }

    #[test]
    fn custom_overrides_stay_apart_from_builtins() {
        let modules = parse(
            r#"
            [appearance.modules.tray]
            font_size = "sm"

            [appearance.modules.custom.tray]
            font_size = "lg"

            [appearance.modules.custom.default]
            font_size = "xs"
            "#,
        )
        .unwrap()
        .appearance
        .modules;

        assert_eq!(
            modules.overrides[&ModuleName::Tray].font_size,
            Some(FontSizeScale::Sm)
        );
        assert_eq!(
            modules.overrides[&ModuleName::Custom("tray".into())].font_size,
            Some(FontSizeScale::Lg)
        );
        assert_eq!(
            modules.overrides[&ModuleName::Custom("default".into())].font_size,
            Some(FontSizeScale::Xs)
        );
        assert_eq!(modules.default, ModuleDefaultStyle::default());
    }

    #[test]
    fn reports_options_outside_their_table() {
        let ignored = ignored_fields(
            r#"
            [appearance.modules.default]
            font_size = "sm"
            spacing = "xs"
            "#,
        );
        assert_eq!(
            ignored,
            [
                "appearance.modules.default.font_size",
                "appearance.modules.default.spacing",
            ]
        );
    }

    #[test]
    fn syntax_error_is_a_parse_error() {
        assert!(parse_config("position = \"unterminated").is_err());
        assert!(parse_config("[bar").is_err());
        assert!(parse_config("position = 5").is_err());
    }

    #[test]
    fn rejects_non_finite_scale_factor_and_opacity() {
        for toml in [
            "[appearance]\nscale_factor = nan",
            "[appearance]\nscale_factor = inf",
            "[appearance]\nopacity = nan",
            "[appearance]\nopacity = inf",
            "[appearance.opacity]\ndefault = nan",
        ] {
            assert!(parse_config(toml).is_err(), "{toml}");
        }
    }

    #[test]
    fn backdrop_is_clamped_into_range() {
        let backdrop = |toml: &str| parse(toml).unwrap().appearance.menu.backdrop;
        assert_eq!(backdrop("[appearance.menu]\nbackdrop = 2"), 1.0);
        assert_eq!(backdrop("[appearance.menu]\nbackdrop = -1"), 0.0);
        assert_eq!(backdrop("[appearance.menu]\nbackdrop = nan"), 0.0);
        assert_eq!(backdrop("[appearance.menu]\nbackdrop = 0.3"), 0.3);
    }

    fn temp_config(name: &str, content: Option<&str>) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("ashell-config-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        if let Some(content) = content {
            std::fs::write(&path, content).unwrap();
        }
        path
    }

    fn cleanup(path: &Path) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn explicit_missing_config_is_an_error() {
        let path = temp_config("missing", None);
        assert!(get_config(Some(&path)).is_err());
        cleanup(&path);
    }

    #[test]
    fn explicit_invalid_config_is_an_error() {
        let path = temp_config("invalid", Some("position = 5\n"));
        assert!(get_config(Some(&path)).is_err());
        cleanup(&path);
    }

    #[test]
    fn explicit_valid_config_is_loaded() {
        let path = temp_config("valid", Some("language = \"xx-test\"\n"));
        let (config, resolved) = get_config(Some(&path)).unwrap();
        assert_eq!(resolved, path);
        assert_eq!(config.language.as_deref(), Some("xx-test"));
        cleanup(&path);
    }
}
