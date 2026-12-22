use std::collections::HashSet;
use sysinfo::Disks;

#[derive(Debug, Clone)]
pub struct StorageEntry {
    pub mount_point: String,
    pub device: String,
    pub fs_type: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
    pub usage_percent: Option<f32>,
}

pub fn collect_storage(disks: &Disks) -> Vec<StorageEntry> {
    let mut seen_mounts = HashSet::new();
    let mut entries = Vec::new();

    for disk in disks {
        let mount = disk.mount_point().to_string_lossy().to_string();
        if mount.is_empty() || !seen_mounts.insert(mount.clone()) {
            continue;
        }
        let fs = disk.file_system().to_string_lossy().to_lowercase();
        if matches!(
            fs.as_str(),
            "tmpfs" | "devtmpfs" | "squashfs" | "overlay" | "proc" | "sysfs" | "efivarfs"
        ) {
            continue;
        }
        let total = disk.total_space();
        if total == 0 {
            continue;
        }
        let available = disk.available_space().min(total);
        let used = total.saturating_sub(available);
        let usage_percent = Some(((used as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as f32);

        entries.push(StorageEntry {
            mount_point: mount,
            device: disk.name().to_string_lossy().to_string(),
            fs_type: disk.file_system().to_string_lossy().to_string(),
            total_bytes: total,
            used_bytes: used,
            available_bytes: available,
            usage_percent,
        });
    }

    // Put root "/" first, then sort by total capacity descending
    entries.sort_by(|a, b| {
        let a_root = a.mount_point == "/";
        let b_root = b.mount_point == "/";
        b_root
            .cmp(&a_root)
            .then_with(|| b.total_bytes.cmp(&a.total_bytes))
            .then_with(|| a.mount_point.cmp(&b.mount_point))
    });
    // Btrfs subvolumes are one disk with one free space figure.
    let mut devices = HashSet::new();
    entries.retain(|e| devices.insert(e.device.clone()));
    entries
}
