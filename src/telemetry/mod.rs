pub mod cpu;
pub mod gpu;
pub mod memory;
pub mod plot;
pub mod processes;
pub mod storage;

use cpu::CpuSnapshot;
use gpu::{GpuProbe, GpuSnapshot};
use memory::MemorySnapshot;
use plot::{HistoryRing, HistorySample};
use processes::ProcessEntry;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use storage::StorageEntry;
use sysinfo::{Components, Disks, ProcessesToUpdate, System};
use tokio::sync::Notify;

#[derive(Debug, Clone)]
pub struct TelemetrySnapshot {
    pub cpu: CpuSnapshot,
    pub memory: MemorySnapshot,
    pub gpu: GpuSnapshot,
    pub storage: Vec<StorageEntry>,
    pub processes: Vec<ProcessEntry>,
    pub history: HistoryRing,
    pub active: bool,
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
        Some(v) if v.is_finite() => format!("{v:.1} °C"),
        _ => "—".to_string(),
    }
}

pub fn format_opt_watts(draw: Option<f32>, limit: Option<f32>) -> String {
    match (draw, limit) {
        (Some(d), Some(l)) if d.is_finite() && l.is_finite() => format!("{d:.0} / {l:.0} Вт"),
        (Some(d), None) if d.is_finite() => format!("{d:.0} Вт"),
        _ => "—".to_string(),
    }
}

pub fn format_gib(bytes: u64) -> String {
    format!("{:.1} ГБ", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
}

pub fn format_opt_mib(value: Option<f64>) -> String {
    match value {
        Some(v) if v.is_finite() => format!("{v:.1} MiB"),
        _ => "—".to_string(),
    }
}

pub fn os_kernel_label() -> String {
    let os = System::long_os_version()
        .ok()
        .or_else(|| System::name().ok())
        .unwrap_or_else(|| "Linux".to_string());
    match System::kernel_version().ok() {
        Some(k) if !k.trim().is_empty() => format!("{os} · Linux {k}"),
        _ => os,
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
    let s = total % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

pub fn local_datetime_label() -> String {
    use std::sync::OnceLock;
    use std::time::{SystemTime, UNIX_EPOCH};

    static TZ_OFFSET_SECS: OnceLock<i64> = OnceLock::new();
    let offset = *TZ_OFFSET_SECS.get_or_init(|| {
        std::process::Command::new("date")
            .arg("+%z")
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .and_then(|s| {
                let s = s.trim();
                if s.len() < 5 {
                    return None;
                }
                let sign = if s.starts_with('-') { -1 } else { 1 };
                let hh = s[1..3].parse::<i64>().ok()?;
                let mm = s[3..5].parse::<i64>().ok()?;
                Some(sign * (hh * 3600 + mm * 60))
            })
            .unwrap_or(0)
    });

    let unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
        + offset;
    let days = unix.div_euclid(86_400);
    let secs_of_day = unix.rem_euclid(86_400);
    let hour = secs_of_day / 3600;
    let min = (secs_of_day % 3600) / 60;
    let wd_idx = (days + 3).rem_euclid(7) as usize;
    let weekdays = ["Пн", "Вт", "Ср", "Чт", "Пт", "Сб", "Вс"];
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    let months = [
        "января",
        "февраля",
        "марта",
        "апреля",
        "мая",
        "июня",
        "июля",
        "августа",
        "сентября",
        "октября",
        "ноября",
        "декабря",
    ];
    let month_name = months.get((m - 1) as usize).copied().unwrap_or("");
    format!(
        "{}, {} {} {} • {:02}:{:02}",
        weekdays[wd_idx], d, month_name, year, hour, min
    )
}

pub struct TelemetryControls {
    pub active: AtomicBool,
    pub interval_ms: AtomicU64,
    pub force_refresh: Notify,
}

impl TelemetryControls {
    pub fn new(interval_ms: u64) -> Arc<Self> {
        Arc::new(Self {
            active: AtomicBool::new(true),
            interval_ms: AtomicU64::new(interval_ms.clamp(500, 5000)),
            force_refresh: Notify::new(),
        })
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
}

impl TelemetryCollector {
    pub fn new() -> Self {
        let mut system = System::new().expect("sysinfo System supported on Linux");
        system.refresh_cpu_all();
        system.refresh_memory();
        system.refresh_processes(ProcessesToUpdate::All, true);
        let components = Components::new_with_refreshed_list()
            .expect("sysinfo Components supported on Linux");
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
        }
    }

    pub fn sample(&mut self, active: bool) -> TelemetrySnapshot {
        self.system.refresh_cpu_all();
        self.system.refresh_memory();
        self.system.refresh_processes(ProcessesToUpdate::All, true);
        self.components.refresh(true);
        if self.tick_count.is_multiple_of(5) {
            self.disks.refresh(true);
        }
        self.tick_count = self.tick_count.wrapping_add(1);

        let cpu = CpuSnapshot::collect(&self.system, &self.components, self.baseline_ready);
        let memory = MemorySnapshot::collect(&self.system);
        let gpu = self.gpu_probe.collect();
        let storage = storage::collect_storage(&self.disks);
        let processes = processes::collect_top_processes(&self.system, 14, self.baseline_ready);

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
            active,
        }
    }
}

impl Default for TelemetryCollector {
    fn default() -> Self {
        Self::new()
    }
}

/// Spawns the non-blocking background telemetry polling task on the Tokio runtime.
pub fn spawn_telemetry_loop<F>(
    handle: &tokio::runtime::Handle,
    controls: Arc<TelemetryControls>,
    on_snapshot: F,
) where
    F: Fn(TelemetrySnapshot) + Send + Sync + 'static,
{
    let callback = Arc::new(on_snapshot);
    handle.spawn(async move {
        // Initialize collector off the UI thread (sysinfo + optional NVML probe)
        let mut collector = tokio::task::spawn_blocking(TelemetryCollector::new)
            .await
            .unwrap_or_default();

        // Warm-up delay so first CPU delta is genuine rather than 0%
        tokio::time::sleep(Duration::from_millis(240)).await;

        loop {
            let active = controls.active.load(Ordering::Relaxed);
            if active {
                let (c, snap) = tokio::task::spawn_blocking(move || {
                    let s = collector.sample(true);
                    (collector, s)
                })
                .await
                .expect("telemetry blocking task");
                collector = c;
                callback(snap);
            } else {
                // Even when paused, still keep NEXUS own RSS fresh via /proc/self/statm
                let (c, snap) = tokio::task::spawn_blocking(move || {
                    let mut s = collector.sample(false);
                    s.active = false;
                    (collector, s)
                })
                .await
                .expect("telemetry rss task");
                collector = c;
                callback(snap);
            }

            let wait_ms = if active {
                controls.interval_ms.load(Ordering::Relaxed).clamp(500, 5000)
            } else {
                4000
            };

            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(wait_ms)) => {}
                _ = controls.force_refresh.notified() => {}
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatting_never_fakes_none_as_zero() {
        assert_eq!(format_opt_percent(None), "—");
        assert_eq!(format_opt_percent(Some(f32::NAN)), "—");
        assert_eq!(format_opt_percent(Some(42.4)), "42%");
        assert_eq!(format_opt_temp(None), "—");
        assert_eq!(format_opt_temp(Some(54.25)), "54.2 °C");
        assert_eq!(format_opt_watts(None, None), "—");
        assert_eq!(format_opt_watts(Some(68.0), Some(300.0)), "68 / 300 Вт");
        assert_eq!(format_opt_mib(None), "—");
        assert_eq!(format_opt_mib(Some(48.35)), "48.4 MiB");
    }

    #[test]
    fn collector_produces_valid_linux_snapshot() {
        let mut collector = TelemetryCollector::new();
        let first = collector.sample(true);
        // Before baseline settles, CPU usage must be None (never faked as 0%)
        assert!(first.cpu.total_usage_percent.is_none());
        assert!(first.memory.total_bytes > 0);
        assert!(first.memory.self_rss_mib.is_some());

        std::thread::sleep(Duration::from_millis(120));
        let second = collector.sample(true);
        assert!(second.cpu.total_usage_percent.is_some());
        assert_eq!(second.history.samples().len(), 1);
    }
}
