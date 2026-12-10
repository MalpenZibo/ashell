//! What the machine is doing: CPU, memory, temperature, network and disks.
//!
//! sysinfo can block on a hung network mount, so it samples on threads of
//! its own, never on the caller's: one for the disks, one for the rest, so
//! a disk that hangs holds up nothing else.

use futures::{
    Stream, StreamExt,
    channel::mpsc,
    future::{Either, ready},
    stream,
};
use log::{info, warn};
use std::{
    net::IpAddr,
    thread,
    time::{Duration, Instant},
};
use sysinfo::{Components, CpuRefreshKind, Disks, Networks, RefreshKind, System};

/// A kind of temperature sensor, found by the labels its drivers give it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize))]
pub enum SensorKind {
    #[default]
    Cpu,
    Gpu,
    Acpi,
    Nvme,
}

/// The temperature sensor to read.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize), serde(untagged))]
pub enum TemperatureSensor {
    /// The first sensor of this kind found.
    Kind(SensorKind),
    /// The sensor of this label, as sysinfo builds it ("k10temp Tctl"); the
    /// CPU's when there is none.
    Label(String),
}

impl Default for TemperatureSensor {
    fn default() -> Self {
        Self::Kind(SensorKind::default())
    }
}

/// What to sample, and how often.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SystemInfoOptions {
    /// How often the machine, and its disks apart, are sampled.
    pub interval: Duration,
    pub sensor: TemperatureSensor,
    /// The mount points of the disks to report, in this order. Every disk
    /// that is not removable, by mount point, when `None`.
    pub mounts: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SystemInfoData {
    pub host: String,
    pub uptime: Duration,
    pub cpu: Cpu,
    pub memory: Usage,
    pub swap: Usage,
    pub temperature: Option<Temperature>,
    /// `None` until the disks are first read.
    pub disks: Option<Vec<Disk>>,
    pub network: Option<Network>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cpu {
    /// Across all cores, from 0 to 100.
    pub usage: f32,
    /// The cores' average, in MHz.
    pub frequency: f32,
    pub brand: String,
    pub cores: Option<usize>,
    pub threads: usize,
}

/// Bytes in use out of a total.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Usage {
    pub used: u64,
    pub total: u64,
}

impl Usage {
    /// From 0 to 100, 0 when there is nothing to use.
    pub fn percent(&self) -> f32 {
        if self.total == 0 {
            0.0
        } else {
            self.used as f32 / self.total as f32 * 100.0
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Temperature {
    pub celsius: f32,
    /// The sensor read, as sysinfo labels it.
    pub sensor: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Disk {
    pub mount: String,
    pub usage: Usage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Network {
    /// The lowest address of the first wired, wireless, bridged or bonded
    /// interface that has one.
    pub ip: IpAddr,
    /// Bytes a second, across those interfaces: 0 on the first sample.
    pub down: u64,
    pub up: u64,
}

#[derive(Debug, Clone)]
pub struct SystemInfo {
    options: SystemInfoOptions,
}

impl SystemInfo {
    pub fn new(options: SystemInfoOptions) -> Self {
        Self { options }
    }

    /// Yields a snapshot each time the machine or its disks are read, from
    /// the machine's first reading on, the disks in it as of their last
    /// one. Each stream samples on threads of its own, which end with it.
    pub fn updates(&self) -> impl Stream<Item = SystemInfoData> + Send + 'static {
        let SystemInfoOptions {
            interval,
            sensor,
            mounts,
        } = self.options.clone();

        let stats = sample_every("ashell:sysinfo", interval, move || {
            let mut sampler = Sampler::new(sensor);
            move || sampler.sample()
        });
        let disks = sample_every("ashell:disks", interval, move || {
            let mut disks = Disks::new_with_refreshed_list();
            move || read_disks(&mut disks, mounts.as_deref())
        });

        stream::select(stats.map(Either::Left), disks.map(Either::Right))
            .scan((None::<SystemInfoData>, None), |(data, disks), sample| {
                match sample {
                    Either::Left(stats) => *data = Some(stats),
                    Either::Right(read) => *disks = Some(read),
                }
                let snapshot = data.clone().map(|data| SystemInfoData {
                    disks: disks.clone(),
                    ..data
                });
                ready(Some(snapshot))
            })
            .filter_map(ready)
    }
}

/// Runs what `start` returns every `interval` on a thread named `name`,
/// until the receiver is dropped. A sample the receiver is not ready for is
/// dropped.
fn sample_every<T, F>(
    name: &str,
    interval: Duration,
    start: impl FnOnce() -> F + Send + 'static,
) -> mpsc::Receiver<T>
where
    T: Send + 'static,
    F: FnMut() -> T,
{
    let (mut tx, rx) = mpsc::channel(1);
    let spawned = thread::Builder::new()
        .name(name.to_string())
        .spawn(move || {
            let mut sample = start();
            while !tx.is_closed() {
                let _ = tx.try_send(sample());
                thread::sleep(interval);
            }
        });
    if let Err(e) = spawned {
        warn!("Failed to spawn {name} thread: {e}");
    }

    rx
}

struct Sampler {
    system: System,
    components: Components,
    networks: Networks,
    sensor: TemperatureSensor,
    sensor_label: Option<String>,
    last_reading: Option<f32>,
    last_check: Option<Instant>,
    host: String,
    brand: String,
    cores: Option<usize>,
}

impl Sampler {
    fn new(sensor: TemperatureSensor) -> Self {
        let system =
            System::new_with_specifics(RefreshKind::nothing().with_cpu(CpuRefreshKind::nothing()));
        let brand = system
            .cpus()
            .first()
            .map(|cpu| cpu.brand().trim().to_string())
            .unwrap_or_default();

        Self {
            system,
            components: Components::new_with_refreshed_list(),
            networks: Networks::new_with_refreshed_list(),
            sensor,
            sensor_label: None,
            last_reading: None,
            last_check: None,
            host: System::host_name().unwrap_or_default(),
            brand,
            cores: System::physical_core_count(),
        }
    }

    fn sample(&mut self) -> SystemInfoData {
        self.system.refresh_memory();
        self.system.refresh_cpu_all();

        // Only the sensor in use: reading every hwmon sensor takes tens of ms.
        match self.sensor_label.as_deref() {
            Some(label) => self
                .components
                .iter_mut()
                .filter(|c| c.label() == label)
                .for_each(|c| c.refresh()),
            None => self.components.refresh(true),
        }
        self.networks.refresh(true);

        let cpus = self.system.cpus();
        let cpu = Cpu {
            usage: self.system.global_cpu_usage(),
            frequency: cpus.iter().map(|cpu| cpu.frequency() as f32).sum::<f32>()
                / cpus.len() as f32,
            brand: self.brand.clone(),
            cores: self.cores,
            threads: cpus.len(),
        };
        let memory = Usage {
            used: self.system.total_memory() - self.system.available_memory(),
            total: self.system.total_memory(),
        };
        let swap = Usage {
            used: self.system.total_swap() - self.system.free_swap(),
            total: self.system.total_swap(),
        };

        SystemInfoData {
            host: self.host.clone(),
            uptime: Duration::from_secs(System::uptime()),
            cpu,
            memory,
            swap,
            temperature: self.temperature(),
            disks: None,
            network: self.network(),
        }
    }

    /// The sensor is found once, and again if it goes away.
    fn temperature(&mut self) -> Option<Temperature> {
        if self.sensor_label.is_none() {
            self.sensor_label = sensor_label(&self.sensor, &self.components);
        }

        let read = |components: &Components, label: &str| {
            components
                .iter()
                .find(|c| c.label() == label)
                .and_then(|c| c.temperature())
        };
        let mut reading = self
            .sensor_label
            .as_deref()
            .and_then(|label| read(&self.components, label));

        if reading.is_none()
            && let Some(label) = self.sensor_label.clone()
        {
            // A sensor that refuses a read (amdgpu while the dGPU is suspended)
            // is still listed after a full refresh: it keeps its last value.
            self.components.refresh(true);
            if self.components.iter().any(|c| c.label() == label) {
                reading = read(&self.components, &label).or(self.last_reading);
            } else {
                warn!("Cached sensor '{label}' invalid; re-detecting");
                self.sensor_label = sensor_label(&self.sensor, &self.components);
                reading = self
                    .sensor_label
                    .as_deref()
                    .and_then(|label| read(&self.components, label));
            }
        }

        self.last_reading = reading;

        Some(Temperature {
            celsius: reading?,
            sensor: self.sensor_label.clone()?,
        })
    }

    fn network(&mut self) -> Option<Network> {
        let elapsed = self.last_check.map(|last| last.elapsed());

        let mut interfaces: Vec<_> = self
            .networks
            .iter()
            .filter_map(|(name, data)| interface_priority(name).map(|p| (p, name.as_str(), data)))
            .collect();
        interfaces.sort_by_key(|(priority, name, _)| (*priority, *name));

        let ip = interfaces
            .iter()
            .find_map(|(_, _, data)| data.ip_networks().iter().map(|ip| ip.addr).min());
        let received = interfaces.iter().map(|(_, _, data)| data.received()).sum();
        let transmitted = interfaces
            .iter()
            .map(|(_, _, data)| data.transmitted())
            .sum();

        let network = ip.map(|ip| Network {
            ip,
            down: per_second(received, elapsed),
            up: per_second(transmitted, elapsed),
        });
        self.last_check = network.as_ref().map(|_| Instant::now());

        network
    }
}

/// Bytes a second over the whole seconds `elapsed`, 0 without any.
fn per_second(bytes: u64, elapsed: Option<Duration>) -> u64 {
    match elapsed.map(|elapsed| elapsed.as_secs()) {
        None | Some(0) => 0,
        Some(secs) => bytes / secs,
    }
}

/// Where Linux network interfaces named so come in the order to prefer
/// them, `None` for those to ignore.
fn interface_priority(name: &str) -> Option<usize> {
    const PREFIXES: &[&str] = &["en", "eth", "wl", "br", "bond"];
    PREFIXES.iter().position(|p| name.starts_with(p))
}

fn read_disks(disks: &mut Disks, mounts: Option<&[String]>) -> Vec<Disk> {
    disks.refresh(true);

    let found = disks
        .iter()
        .filter(|d| !d.is_removable() && d.total_space() != 0)
        .map(|d| Disk {
            mount: d.mount_point().display().to_string(),
            usage: Usage {
                used: d.total_space() - d.available_space(),
                total: d.total_space(),
            },
        })
        .collect();

    pick_disks(found, mounts)
}

/// Those of `mounts`, in its order, or all of them by mount point.
fn pick_disks(mut disks: Vec<Disk>, mounts: Option<&[String]>) -> Vec<Disk> {
    match mounts {
        Some(mounts) => {
            disks.retain(|d| mounts.contains(&d.mount));
            disks.sort_by_key(|d| mounts.iter().position(|m| *m == d.mount));
        }
        None => disks.sort_by(|a, b| a.mount.cmp(&b.mount)),
    }

    disks
}

enum SensorMatch<'a> {
    Exact(&'a [&'a str]),
    StartsWith(&'a [&'a str]),
    Contains(&'a [&'a str]),
}

static CPU_MATCHES: [SensorMatch<'static>; 3] = [
    SensorMatch::Exact(&[
        "coretemp Package id 0",
        "coretemp Core 0",
        "coretemp Physical id 0",
        "k10temp Tdie",
        "k10temp Tctl",
    ]),
    SensorMatch::StartsWith(&["k10temp", "applesmc"]),
    // Qualcomm (Snapdragon) and other ARM SoCs expose per-core sensors named
    // `cpu_<cluster>_<core>_<n>_thermal` (and `cpu_thermal` on some boards).
    SensorMatch::StartsWith(&["cpu_"]),
];

static GPU_MATCHES: [SensorMatch<'static>; 4] = [
    SensorMatch::StartsWith(&["xe"]),
    SensorMatch::Exact(&["amdgpu edge", "nouveau temp1"]),
    SensorMatch::Contains(&["nvidia"]),
    // Qualcomm (Snapdragon) Adreno GPUs expose `gpu_<n>_<m>_thermal` plus a
    // `gpuss_<n>_thermal` subsystem sensor.
    SensorMatch::StartsWith(&["gpu_", "gpuss"]),
];

static ACPI_MATCHES: [SensorMatch<'static>; 1] =
    [SensorMatch::Exact(&["acpitz temp1", "acpitz temp0"])];

static NVME_MATCHES: [SensorMatch<'static>; 1] = [SensorMatch::StartsWith(&["nvme"])];

fn sensor_label(sensor: &TemperatureSensor, components: &Components) -> Option<String> {
    let labels: Vec<&str> = components.iter().map(|c| c.label()).collect();
    pick_sensor(sensor, &labels).map(str::to_string)
}

/// The label of `sensor` among `labels`.
fn pick_sensor<'a>(sensor: &TemperatureSensor, labels: &[&'a str]) -> Option<&'a str> {
    let kind = match sensor {
        TemperatureSensor::Label(label) => {
            if let Some(found) = labels.iter().find(|l| **l == label) {
                info!("Using manually configured temperature sensor: {found}");
                return Some(found);
            }
            warn!(
                "Configured temperature sensor '{label}' not found, falling back to Cpu auto-detection"
            );
            SensorKind::Cpu
        }
        TemperatureSensor::Kind(kind) => *kind,
    };

    let matches: &[SensorMatch] = match kind {
        SensorKind::Cpu => &CPU_MATCHES,
        SensorKind::Gpu => &GPU_MATCHES,
        SensorKind::Acpi => &ACPI_MATCHES,
        SensorKind::Nvme => &NVME_MATCHES,
    };

    let found = find_sensor(labels, matches);
    match found {
        Some(label) => info!("Auto-detected temperature sensor for {kind:?}: {label}"),
        None => warn!("No temperature sensor found for {kind:?} type"),
    }

    found
}

fn find_sensor<'a>(labels: &[&'a str], matches: &[SensorMatch]) -> Option<&'a str> {
    matches.iter().find_map(|m| match m {
        SensorMatch::Exact(wanted) => wanted
            .iter()
            .find_map(|wanted| labels.iter().find(|l| *l == wanted).copied()),
        SensorMatch::StartsWith(prefixes) => prefixes
            .iter()
            .find_map(|prefix| labels.iter().find(|l| l.starts_with(prefix)).copied()),
        SensorMatch::Contains(parts) => parts.iter().find_map(|part| {
            labels
                .iter()
                .find(|l| l.to_lowercase().contains(part))
                .copied()
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pick(sensor: TemperatureSensor, labels: &[&'static str]) -> Option<&'static str> {
        pick_sensor(&sensor, labels)
    }

    fn kind(kind: SensorKind) -> TemperatureSensor {
        TemperatureSensor::Kind(kind)
    }

    #[test]
    fn the_cpu_sensor_prefers_the_package_to_a_core() {
        let labels = ["coretemp Core 0", "acpitz temp1", "coretemp Package id 0"];

        assert_eq!(
            pick(kind(SensorKind::Cpu), &labels),
            Some("coretemp Package id 0")
        );
    }

    #[test]
    fn the_cpu_sensor_falls_back_to_a_prefix() {
        assert_eq!(
            pick(kind(SensorKind::Cpu), &["nvme Composite", "k10temp Tccd1"]),
            Some("k10temp Tccd1")
        );
        assert_eq!(
            pick(kind(SensorKind::Cpu), &["cpu_0_0_0_thermal"]),
            Some("cpu_0_0_0_thermal")
        );
    }

    #[test]
    fn the_gpu_sensor_matches_nvidia_in_any_case() {
        assert_eq!(
            pick(kind(SensorKind::Gpu), &["k10temp Tctl", "NVIDIA GPU"]),
            Some("NVIDIA GPU")
        );
        assert_eq!(
            pick(kind(SensorKind::Gpu), &["gpuss_0_thermal"]),
            Some("gpuss_0_thermal")
        );
    }

    #[test]
    fn acpi_and_nvme_sensors_are_found() {
        let labels = ["nvme Composite CT1000", "acpitz temp1"];

        assert_eq!(pick(kind(SensorKind::Acpi), &labels), Some("acpitz temp1"));
        assert_eq!(
            pick(kind(SensorKind::Nvme), &labels),
            Some("nvme Composite CT1000")
        );
    }

    #[test]
    fn no_sensor_of_the_kind_is_none() {
        assert_eq!(pick(kind(SensorKind::Gpu), &["k10temp Tctl"]), None);
    }

    #[test]
    fn a_label_is_used_as_it_is() {
        let labels = ["k10temp Tctl", "nvme Composite"];
        let sensor = TemperatureSensor::Label("nvme Composite".into());

        assert_eq!(pick(sensor, &labels), Some("nvme Composite"));
    }

    #[test]
    fn a_missing_label_falls_back_to_the_cpu() {
        let sensor = TemperatureSensor::Label("it8688 temp1".into());

        assert_eq!(pick(sensor, &["k10temp Tctl"]), Some("k10temp Tctl"));
    }

    #[test]
    fn interfaces_come_wired_first_and_virtual_ones_not_at_all() {
        assert_eq!(interface_priority("enp3s0"), Some(0));
        assert_eq!(interface_priority("eth0"), Some(1));
        assert_eq!(interface_priority("wlan0"), Some(2));
        assert_eq!(interface_priority("br0"), Some(3));
        assert_eq!(interface_priority("bond0"), Some(4));
        assert_eq!(interface_priority("lo"), None);
        assert_eq!(interface_priority("docker0"), None);
        assert_eq!(interface_priority("tun0"), None);
    }

    #[test]
    fn usage_is_a_percent_of_the_total() {
        assert_eq!(Usage { used: 1, total: 4 }.percent(), 25.0);
        assert_eq!(Usage { used: 0, total: 0 }.percent(), 0.0);
    }

    #[test]
    fn rates_count_whole_seconds() {
        assert_eq!(per_second(10_000, None), 0);
        assert_eq!(per_second(10_000, Some(Duration::from_millis(900))), 0);
        assert_eq!(
            per_second(10_000, Some(Duration::from_millis(5_400))),
            2_000
        );
    }

    fn disk(mount: &str) -> Disk {
        Disk {
            mount: mount.into(),
            usage: Usage::default(),
        }
    }

    fn mounts(disks: &[Disk]) -> Vec<&str> {
        disks.iter().map(|d| d.mount.as_str()).collect()
    }

    #[test]
    fn disks_come_by_mount_point() {
        let disks = pick_disks(vec![disk("/home"), disk("/"), disk("/boot")], None);

        assert_eq!(mounts(&disks), ["/", "/boot", "/home"]);
    }

    #[test]
    fn disks_asked_for_come_in_their_order() {
        let wanted = ["/home".to_string(), "/".to_string(), "/srv".to_string()];
        let disks = pick_disks(vec![disk("/"), disk("/boot"), disk("/home")], Some(&wanted));

        assert_eq!(mounts(&disks), ["/home", "/"]);
    }
}
