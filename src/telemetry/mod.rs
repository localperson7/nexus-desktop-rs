pub mod cpu;
pub mod gpu;
pub mod memory;
pub mod plot;
pub mod processes;
pub mod state;
pub mod storage;
pub mod strain;

use cpu::CpuSnapshot;
use gpu::{GpuProbe, GpuSnapshot};
use memory::MemorySnapshot;
use plot::{HistoryRing, HistorySample};
use processes::ProcessEntry;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::time::Duration;
use storage::StorageEntry;
use sysinfo::{Components, Disks, ProcessRefreshKind, ProcessesToUpdate, System};
use tokio::sync::Notify;

#[derive(Debug, Clone)]
pub struct TelemetrySnapshot {
    pub cpu: CpuSnapshot,
    pub memory: MemorySnapshot,
    pub gpu: GpuSnapshot,
    pub storage: Vec<StorageEntry>,
    pub processes: Vec<ProcessEntry>,
    pub history: HistoryRing,
}

impl TelemetrySnapshot {
    pub fn primary_disk_usage(&self) -> Option<f32> {
        self.storage.first().and_then(|d| d.usage_percent)
    }
}

pub fn format_opt_percent(value: Option<f32>) -> String {
    match value {
        Some(v) if v.is_finite() => format!("{}%", v.round() as i32),
        _ => "—".to_string(),
    }
}

pub fn format_opt_temp(value: Option<f32>) -> String {
    match value {
        Some(v) if v.is_finite() => format!("{v:.0} °C"),
        _ => "—".to_string(),
    }
}

pub fn format_opt_watts(draw: Option<f32>, limit: Option<f32>) -> String {
    match (draw, limit) {
        (Some(d), Some(l)) if d.is_finite() && l.is_finite() => {
            crate::tr!("{} / {} Вт", format_args!("{d:.0}"), format_args!("{l:.0}"))
        }
        (Some(d), None) if d.is_finite() => crate::tr!("{} Вт", format_args!("{d:.0}")),
        _ => "—".to_string(),
    }
}

/// One decimal, with a comma in Russian; whole numbers from 100 up.
pub fn format_number(value: f64) -> String {
    if value >= 99.95 {
        format!("{value:.0}")
    } else {
        let text = format!("{value:.1}");
        if crate::lang::english() {
            text
        } else {
            text.replace('.', ",")
        }
    }
}

pub fn format_gib(bytes: u64) -> String {
    let gib = bytes as f64 / (1024.0 * 1024.0 * 1024.0);
    crate::tr!("{} ГБ", format_number(gib))
}

pub fn format_opt_mib(value: Option<f64>) -> String {
    match value {
        Some(v) if v.is_finite() => crate::tr!("{} МБ", format_args!("{v:.0}")),
        _ => "—".to_string(),
    }
}

pub fn os_kernel_label() -> String {
    let os = System::name().unwrap_or_else(|_| "Linux".to_string());
    let kernel = System::kernel_version().unwrap_or_default();
    short_os(&os, &kernel)
}

/// "CachyOS Linux" and "7.3.9-2-cachyos" become "CachyOS · Linux 7.3.9".
fn short_os(os: &str, kernel: &str) -> String {
    let name = os.strip_suffix(" Linux").unwrap_or(os);
    match kernel.split('-').next().unwrap_or_default() {
        "" => name.to_string(),
        k => format!("{name} · Linux {k}"),
    }
}

pub fn uptime_label() -> String {
    let Ok(raw) = std::fs::read_to_string("/proc/uptime") else {
        return "—".to_string();
    };
    let Some(secs_f) = raw
        .split_whitespace()
        .next()
        .and_then(|s| s.parse::<f64>().ok())
    else {
        return "—".to_string();
    };
    let total = secs_f.max(0.0) as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    if h >= 24 {
        crate::tr!("{} д {} ч", h / 24, h % 24)
    } else {
        crate::tr!("{} ч {} мин", h, format_args!("{m:02}"))
    }
}

pub fn local_datetime_label() -> String {
    use chrono::{Datelike, Timelike};
    const DAYS: [&str; 7] = ["Пн", "Вт", "Ср", "Чт", "Пт", "Сб", "Вс"];
    let months: [&str; 12] = [
        crate::lang::t("января"),
        crate::lang::t("февраля"),
        crate::lang::t("марта"),
        crate::lang::t("апреля"),
        crate::lang::t("мая"),
        crate::lang::t("июня"),
        crate::lang::t("июля"),
        crate::lang::t("августа"),
        crate::lang::t("сентября"),
        crate::lang::t("октября"),
        crate::lang::t("ноября"),
        crate::lang::t("декабря"),
    ];
    let now = chrono::Local::now();
    format!(
        "{}, {} {}, {:02}:{:02}",
        crate::lang::t(DAYS[now.weekday().num_days_from_monday() as usize]),
        now.day(),
        months[now.month0() as usize],
        now.hour(),
        now.minute()
    )
}

pub fn local_hour() -> u32 {
    chrono::Timelike::hour(&chrono::Local::now())
}

pub fn format_size(bytes: u64) -> String {
    let mib = bytes as f64 / (1024.0 * 1024.0);
    if mib >= 1024.0 {
        format_gib(bytes)
    } else if mib >= 1.0 {
        crate::tr!("{} МБ", format_number(mib))
    } else {
        crate::tr!("{} КБ", bytes.div_ceil(1024))
    }
}

/// How much to read on each tick. Reading every process costs far more than the rest together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Detail {
    /// The window is not on screen: only what the history needs.
    History,
    Sensors,
    Processes,
}

pub struct TelemetryControls {
    pub active: AtomicBool,
    pub interval_ms: AtomicU64,
    pub detail: AtomicU8,
    /// Processes are ordered by memory instead of processor time.
    pub by_memory: AtomicBool,
    pub force_refresh: Notify,
}

impl TelemetryControls {
    pub fn new(interval_ms: u64) -> Arc<Self> {
        Arc::new(Self {
            active: AtomicBool::new(true),
            interval_ms: AtomicU64::new(interval_ms.clamp(500, 5000)),
            detail: AtomicU8::new(Detail::Sensors as u8),
            by_memory: AtomicBool::new(false),
            force_refresh: Notify::new(),
        })
    }

    fn detail(&self) -> Detail {
        match self.detail.load(Ordering::Relaxed) {
            0 => Detail::History,
            1 => Detail::Sensors,
            _ => Detail::Processes,
        }
    }
}

pub struct TelemetryCollector {
    system: System,
    components: Components,
    disks: Disks,
    gpu_probe: GpuProbe,
    history: HistoryRing,
    baseline_ready: bool,
    tick_count: u64,
    processes_ready: bool,
}

impl TelemetryCollector {
    pub fn new() -> Self {
        let mut system = System::new().expect("sysinfo System supported on Linux");
        system.refresh_cpu_all();
        system.refresh_memory();
        let components =
            Components::new_with_refreshed_list().expect("sysinfo Components supported on Linux");
        let disks = Disks::new_with_refreshed_list().expect("sysinfo Disks supported on Linux");
        let gpu_probe = GpuProbe::init();

        Self {
            system,
            components,
            disks,
            gpu_probe,
            history: HistoryRing::new(60),
            baseline_ready: false,
            tick_count: 0,
            processes_ready: false,
        }
    }

    pub fn sample(&mut self, detail: Detail, by_memory: bool) -> TelemetrySnapshot {
        self.system.refresh_cpu_all();
        self.system.refresh_memory();
        if detail >= Detail::Sensors {
            self.components.refresh(true);
            if self.tick_count.is_multiple_of(10) {
                self.disks.refresh(true);
            }
            self.tick_count = self.tick_count.wrapping_add(1);
        }
        // CPU shares are differences between two readings, so the first one after a break is
        // not shown.
        let processes_ready = self.processes_ready && detail == Detail::Processes;
        if detail == Detail::Processes {
            self.system.refresh_processes_specifics(
                ProcessesToUpdate::All,
                true,
                ProcessRefreshKind::nothing()
                    .with_cpu()
                    .with_memory()
                    .without_tasks(),
            );
        }
        self.processes_ready = detail == Detail::Processes;

        let cpu = CpuSnapshot::collect(&self.system, &self.components, self.baseline_ready);
        let memory = MemorySnapshot::collect(&self.system);
        let gpu = self.gpu_probe.collect();
        let storage = storage::collect_storage(&self.disks);
        let processes = if detail == Detail::Processes {
            processes::collect_top_processes(&self.system, 14, processes_ready, by_memory)
        } else {
            Vec::new()
        };

        if self.baseline_ready {
            self.history.push(HistorySample {
                cpu: cpu.total_usage_percent,
                ram: memory.usage_percent,
                gpu: gpu.utilization_percent,
            });
        }
        self.baseline_ready = true;

        TelemetrySnapshot {
            cpu,
            memory,
            gpu,
            storage,
            processes,
            history: self.history.clone(),
        }
    }
}

impl Default for TelemetryCollector {
    fn default() -> Self {
        Self::new()
    }
}

/// Spawns the non-blocking background telemetry polling task on the Tokio runtime.
/// `on_strain` hears when a load that lasts begins and ends, whether or not the window is seen.
pub fn spawn_telemetry_loop<F, S>(
    handle: &tokio::runtime::Handle,
    controls: Arc<TelemetryControls>,
    on_snapshot: F,
    on_strain: S,
) where
    F: Fn(TelemetrySnapshot) + Send + Sync + 'static,
    S: Fn(Option<strain::Part>) + Send + 'static,
{
    let callback = Arc::new(on_snapshot);
    handle.spawn(async move {
        // Initialize collector off the UI thread (sysinfo + optional NVML probe)
        let mut collector = tokio::task::spawn_blocking(TelemetryCollector::new)
            .await
            .unwrap_or_default();

        // Warm-up delay so first CPU delta is genuine rather than 0%
        tokio::time::sleep(Duration::from_millis(240)).await;

        let mut interval = controls.interval_ms.load(Ordering::Relaxed);
        let mut strain = strain::Strain::default();
        let mut strained = None;
        loop {
            if !controls.active.load(Ordering::Relaxed) {
                controls.force_refresh.notified().await;
                // The time axis has no room for a gap of unknown length.
                collector.history = HistoryRing::new(60);
                continue;
            }
            let next = controls
                .interval_ms
                .load(Ordering::Relaxed)
                .clamp(500, 5000);
            if next != interval {
                interval = next;
                collector.history = HistoryRing::new(60);
            }
            let detail = controls.detail();
            let by_memory = controls.by_memory.load(Ordering::Relaxed);
            let (c, snap) = tokio::task::spawn_blocking(move || {
                let s = collector.sample(detail, by_memory);
                (collector, s)
            })
            .await
            .expect("telemetry blocking task");
            collector = c;
            let values = [
                snap.cpu.total_usage_percent,
                snap.gpu.utilization_percent,
                snap.memory.usage_percent,
            ];
            let now = strain.read(values, std::time::Instant::now());
            if now != strained {
                strained = now;
                on_strain(now);
            }
            if detail > Detail::History {
                callback(snap);
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(interval)) => {}
                _ = controls.force_refresh.notified() => {
                    // Too short a gap makes CPU shares meaningless.
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_name_fits_its_line() {
        let name = short_os("CachyOS Linux", "7.3.9-2-cachyos");
        assert_eq!(name, "CachyOS · Linux 7.3.9");
        assert_eq!(short_os("Fedora", ""), "Fedora");
    }

    #[test]
    fn numbers_use_a_comma() {
        assert_eq!(format_gib(0), "0,0 ГБ");
        assert_eq!(format_size(1536 * 1024), "1,5 МБ");
        assert_eq!(format_size(450 * 1024 * 1024 * 1024), "450 ГБ");
        assert_eq!(format_size(10), "1 КБ");
    }

    #[test]
    fn formatting_never_fakes_none_as_zero() {
        assert_eq!(format_opt_percent(None), "—");
        assert_eq!(format_opt_percent(Some(f32::NAN)), "—");
        assert_eq!(format_opt_percent(Some(42.4)), "42%");
        assert_eq!(format_opt_temp(None), "—");
        assert_eq!(format_opt_temp(Some(54.25)), "54 °C");
        assert_eq!(format_opt_watts(None, None), "—");
        assert_eq!(format_opt_watts(Some(68.0), Some(300.0)), "68 / 300 Вт");
        assert_eq!(format_opt_mib(None), "—");
        assert_eq!(format_opt_mib(Some(48.35)), "48 МБ");
    }

    #[test]
    fn collector_produces_valid_linux_snapshot() {
        let mut collector = TelemetryCollector::new();
        let first = collector.sample(Detail::Processes, false);
        // Before baseline settles, CPU usage must be None (never faked as 0%)
        assert!(first.cpu.total_usage_percent.is_none());
        assert!(first.memory.total_bytes > 0);
        assert!(first.memory.self_rss_mib.is_some());

        std::thread::sleep(Duration::from_millis(120));
        let second = collector.sample(Detail::Processes, false);
        assert!(second.cpu.total_usage_percent.is_some());
        assert_eq!(second.history.samples().len(), 1);
        assert!(second.processes.iter().any(|p| p.cpu_percent.is_some()));
        // Hidden window: history continues, the process list is not read.
        let hidden = collector.sample(Detail::History, false);
        assert!(hidden.processes.is_empty());
        assert_eq!(hidden.history.samples().len(), 2);
        let back = collector.sample(Detail::Processes, false);
        assert!(back.processes.iter().all(|p| p.cpu_percent.is_none()));
        let heavy = collector.sample(Detail::Processes, true).processes;
        assert!(heavy.is_sorted_by(|a, b| a.rss_mib >= b.rss_mib));
    }
}
