use std::cmp::Ordering;
use sysinfo::System;

#[derive(Debug, Clone)]
pub struct ProcessEntry {
    pub pid: u32,
    pub name: String,
    pub cpu_percent: Option<f32>,
    pub rss_mib: f64,
}

pub fn collect_top_processes(
    system: &System,
    limit: usize,
    baseline_ready: bool,
    by_memory: bool,
) -> Vec<ProcessEntry> {
    let logical_cpus = system.cpus().len().max(1) as f32;
    let mut rows: Vec<ProcessEntry> = system
        .processes()
        .iter()
        .map(|(pid, proc_info)| {
            let cpu_percent = if baseline_ready {
                let normalized = proc_info.cpu_usage() / logical_cpus;
                if normalized.is_finite() {
                    Some(normalized.clamp(0.0, 100.0))
                } else {
                    None
                }
            } else {
                None
            };
            ProcessEntry {
                pid: pid.as_u32(),
                name: proc_info.name().to_string_lossy().to_string(),
                cpu_percent,
                rss_mib: proc_info.memory() as f64 / (1024.0 * 1024.0),
            }
        })
        .collect();

    let cpu = |p: &ProcessEntry| p.cpu_percent.filter(|_| !by_memory);
    rows.sort_by(|a, b| match (cpu(a), cpu(b)) {
        (Some(ac), Some(bc)) => bc
            .partial_cmp(&ac)
            .unwrap_or(Ordering::Equal)
            .then_with(|| b.rss_mib.partial_cmp(&a.rss_mib).unwrap_or(Ordering::Equal))
            .then_with(|| a.pid.cmp(&b.pid)),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => b
            .rss_mib
            .partial_cmp(&a.rss_mib)
            .unwrap_or(Ordering::Equal)
            .then_with(|| a.pid.cmp(&b.pid)),
    });

    rows.truncate(limit);
    rows
}
