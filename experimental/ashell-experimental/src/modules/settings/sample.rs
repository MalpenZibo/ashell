//! A laptop on its battery, with headphones on Bluetooth, the microphone
//! muted, and on Wi-Fi at home with a VPN up: for pictures.

use std::time::Duration;

use ashell_services::airplane::{AirplaneData, AirplaneMode};
use ashell_services::audio::{AudioData, Device, NORMAL_VOLUME, Port, PortKind};
use ashell_services::bluetooth::{BluetoothData, BluetoothDevice, BluetoothState};
use ashell_services::brightness::BrightnessData;
use ashell_services::network::{
    AccessPointData, ActiveConnectionInfo, Backend, ConnectivityState, KnownConnection,
    NetworkData, Vpn,
};
use ashell_services::upower::{
    BatteryData, BatteryStatus, Peripheral, PeripheralDeviceKind, PowerProfile, UPowerData,
};
use guido::prelude::*;

use super::{Idle, Settings};
use crate::bar::BarPanels;
use crate::services::{Linked, NetworkLink, NetworkState, fixed};

pub(super) fn battery(capacity: i64, status: BatteryStatus) -> BatteryData {
    BatteryData {
        capacity,
        status,
        is_discharging: matches!(status, BatteryStatus::Discharging(_)),
        health: None,
    }
}

fn access_point(ssid: &str, strength: u8, frequency: u32, public: bool) -> AccessPointData {
    AccessPointData {
        ssid: ssid.into(),
        strength,
        max_bitrate: 0,
        frequency,
        public,
        working: false,
        path: Default::default(),
        device_path: Default::default(),
    }
}

fn vpn(name: &str) -> Vpn {
    Vpn {
        name: name.into(),
        path: format!("/vpn/{}", name.to_lowercase())
            .try_into()
            .expect("a valid object path"),
    }
}

pub fn network() -> NetworkState {
    let home = AccessPointData {
        working: true,
        ..access_point("Home", 72, 5180, false)
    };

    NetworkState {
        data: Some(NetworkData {
            backend: Backend::NetworkManager,
            wifi_present: true,
            wireless_access_points: vec![
                home.clone(),
                access_point("Neighbours", 58, 2437, false),
                access_point("Café", 40, 2412, true),
            ],
            active_connections: vec![
                ActiveConnectionInfo::WiFi {
                    name: "Home".into(),
                    strength: 72,
                    frequency: 5180,
                    ipv4: None,
                },
                ActiveConnectionInfo::Vpn {
                    name: "Work".into(),
                    object_path: Default::default(),
                    profile_path: vpn("Work").path,
                },
            ],
            known_connections: vec![
                KnownConnection::AccessPoint(home),
                KnownConnection::Vpn(vpn("Lab")),
                KnownConnection::Vpn(vpn("Work")),
            ],
            wifi_enabled: true,
            connectivity: ConnectivityState::Full,
            scanning_nearby_wifi: false,
        }),
        password_requests: Vec::new(),
    }
}

pub fn settings(
    config: Memo<super::SettingsConfig>,
    panels: BarPanels,
    network: Linked<NetworkLink>,
) -> Settings {
    let upower = UPowerData {
        on_battery: Some(true),
        system_battery: Some(battery(
            68,
            BatteryStatus::Discharging(Duration::from_secs(4 * 3600)),
        )),
        peripherals: vec![Peripheral {
            name: "Headphones".into(),
            kind: PeripheralDeviceKind::Headphones,
            data: battery(15, BatteryStatus::Discharging(Duration::ZERO)),
            path: Default::default(),
        }],
        power_profile: PowerProfile::Balanced,
        ..UPowerData::default()
    };
    let bluetooth = BluetoothData {
        state: BluetoothState::Active,
        devices: vec![
            BluetoothDevice {
                name: "Headphones".into(),
                battery: Some(15),
                path: Default::default(),
                connected: true,
                paired: true,
            },
            BluetoothDevice {
                name: "Keyboard".into(),
                battery: None,
                path: Default::default(),
                connected: false,
                paired: true,
            },
            BluetoothDevice {
                name: "Speaker".into(),
                battery: None,
                path: Default::default(),
                connected: false,
                paired: false,
            },
        ],
        discovering: false,
    };

    let device = |name: &str, description: &str, volume: u32, is_mute| Device {
        name: name.into(),
        description: description.into(),
        volume,
        is_mute,
        ports: Vec::new(),
        active_port: None,
    };
    let port = |name: &str, kind| Port {
        name: name.into(),
        description: name.into(),
        kind,
    };
    let audio = AudioData {
        default_sink: "speakers".into(),
        default_source: "microphone".into(),
        sinks: vec![
            Device {
                ports: vec![
                    port("Speakers", PortKind::Speaker),
                    port("Headphones", PortKind::Headphones),
                ],
                active_port: Some("Speakers".into()),
                ..device(
                    "speakers",
                    "Built-in audio",
                    NORMAL_VOLUME * 45 / 100,
                    false,
                )
            },
            device("monitor", "Monitor", NORMAL_VOLUME, false),
        ],
        sources: vec![device(
            "microphone",
            "Microphone",
            NORMAL_VOLUME * 80 / 100,
            true,
        )],
    };

    let settings = Settings {
        asked: std::array::from_fn(|_| super::Asked::new()),
        config,
        upower: fixed(upower),
        audio: fixed(audio),
        bluetooth: fixed(bluetooth),
        brightness: fixed(Some(BrightnessData {
            current: 600,
            max: 1000,
        })),
        network,
        airplane: fixed(AirplaneData {
            mode: AirplaneMode::Off,
            writable: true,
            hardware_blocked: false,
        }),
        idle: Idle {
            inhibited: create_signal(Some(false)).read_only(),
            toggle: create_service::<(), _, _>(|_, _| async {}),
        },
        passwords: super::Passwords::new(network),
    };

    settings.ask_for_passwords(panels);
    settings
}
