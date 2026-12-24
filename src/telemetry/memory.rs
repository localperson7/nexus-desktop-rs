use std::fs;
use sysinfo::System;

#[derive(Debug, Clone)]
pub struct MemorySnapshot {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
    pub usage_percent: Option<f32>,
    pub swap_total_bytes: u64,
    pub swap_used_bytes: u64,
    pub swap_usage_percent: Option<f32>,
    pub self_rss_mib: Option<f64>,
}

impl MemorySnapshot {
    pub fn collect(system: &System) -> Self {
        let total = system.total_memory();
        let used = system.used_memory();
        let available = system.available_memory();
        let usage_percent = if total > 0 {
            Some(((used as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as f32)
        } else {
            None
        };

        let swap_total = system.total_swap();
        let swap_used = system.used_swap();
        let swap_usage_percent = if swap_total > 0 {
            Some(((swap_used as f64 / swap_total as f64) * 100.0).clamp(0.0, 100.0) as f32)
        } else {
            None
        };

        Self {
            total_bytes: total,
            used_bytes: used,
            available_bytes: available,
            usage_percent,
            swap_total_bytes: swap_total,
            swap_used_bytes: swap_used,
            swap_usage_percent,
            self_rss_mib: read_self_rss_mib(),
        }
    }
}

/// Parses resident memory in MiB from `/proc/self/statm` (`size resident shared ...`).
pub fn parse_proc_statm(content: &str, page_size: u64) -> Option<f64> {
    if page_size == 0 {
        return None;
    }
    let resident_pages: u64 = content.split_whitespace().nth(1)?.parse().ok()?;
    let bytes = resident_pages.checked_mul(page_size)?;
    Some(bytes as f64 / (1024.0 * 1024.0))
}

fn page_size_bytes() -> u64 {
    // Parse KernelPageSize from /proc/self/smaps_rollup when available, else standard 4096 B.
    if let Ok(smaps) = fs::read_to_string("/proc/self/smaps_rollup") {
        for line in smaps.lines() {
            if let Some(rest) = line.strip_prefix("KernelPageSize:")
                && let Some(kb_str) = rest.split_whitespace().next()
                && let Ok(kb) = kb_str.parse::<u64>()
                && kb > 0
            {
                return kb.saturating_mul(1024);
            }
        }
    }
    4096
}

/// Reads Untitled Desktop's own resident set size strictly from `/proc/self/statm`.
pub fn read_self_rss_mib() -> Option<f64> {
    let raw = fs::read_to_string("/proc/self/statm").ok()?;
    parse_proc_statm(&raw, page_size_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_proc_statm() {
        // 25600 resident pages * 4096 bytes = 100.0 MiB
        let mib = parse_proc_statm("51200 25600 8192 512 0 12000 0\n", 4096).expect("rss");
        assert!((mib - 100.0).abs() < 0.01);
    }

    #[test]
    fn rejects_invalid_proc_statm() {
        assert!(parse_proc_statm("only_one_field", 4096).is_none());
        assert!(parse_proc_statm("100 bad 0", 4096).is_none());
        assert!(parse_proc_statm("100 200 0", 0).is_none());
    }

    #[test]
    fn reads_live_self_rss_on_linux() {
        let mib = read_self_rss_mib().expect("should read /proc/self/statm on Linux");
        assert!(mib > 0.5 && mib < 16384.0);
    }
}
