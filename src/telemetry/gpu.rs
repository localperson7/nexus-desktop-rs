use nvml_wrapper::Nvml;
use nvml_wrapper::enum_wrappers::device::TemperatureSensor;

#[derive(Debug, Clone)]
pub struct GpuSnapshot {
    pub available: bool,
    pub name: String,
    pub driver_version: Option<String>,
    pub utilization_percent: Option<f32>,
    pub vram_used_bytes: Option<u64>,
    pub vram_total_bytes: Option<u64>,
    pub vram_usage_percent: Option<f32>,
    pub temperature_celsius: Option<f32>,
    pub power_draw_watts: Option<f32>,
    pub power_limit_watts: Option<f32>,
}

impl GpuSnapshot {
    pub fn unavailable() -> Self {
        Self {
            available: false,
            name: "ГП недоступна".to_string(),
            driver_version: None,
            utilization_percent: None,
            vram_used_bytes: None,
            vram_total_bytes: None,
            vram_usage_percent: None,
            temperature_celsius: None,
            power_draw_watts: None,
            power_limit_watts: None,
        }
    }
}

pub struct GpuProbe {
    nvml: Option<Nvml>,
}

impl GpuProbe {
    pub fn init() -> Self {
        Self {
            nvml: Nvml::init().ok(),
        }
    }

    pub fn collect(&self) -> GpuSnapshot {
        let Some(nvml) = &self.nvml else {
            return GpuSnapshot::unavailable();
        };

        let Ok(device) = nvml.device_by_index(0) else {
            return GpuSnapshot::unavailable();
        };

        let name = device
            .name()
            .unwrap_or_else(|_| "NVIDIA GPU".to_string());
        let driver_version = nvml.sys_driver_version().ok();

        let utilization_percent = device
            .utilization_rates()
            .ok()
            .map(|u| (u.gpu as f32).clamp(0.0, 100.0));

        let (vram_used_bytes, vram_total_bytes, vram_usage_percent) =
            match device.memory_info() {
                Ok(mem) if mem.total > 0 => {
                    let pct = ((mem.used as f64 / mem.total as f64) * 100.0).clamp(0.0, 100.0)
                        as f32;
                    (Some(mem.used), Some(mem.total), Some(pct))
                }
                _ => (None, None, None),
            };

        let temperature_celsius = device
            .temperature(TemperatureSensor::Gpu)
            .ok()
            .map(|t| t as f32);

        let power_draw_watts = device.power_usage().ok().map(|mw| mw as f32 / 1000.0);
        let power_limit_watts = device
            .enforced_power_limit()
            .ok()
            .map(|mw| mw as f32 / 1000.0);

        GpuSnapshot {
            available: true,
            name,
            driver_version,
            utilization_percent,
            vram_used_bytes,
            vram_total_bytes,
            vram_usage_percent,
            temperature_celsius,
            power_draw_watts,
            power_limit_watts,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_gpu_has_no_fake_zero_metrics() {
        let g = GpuSnapshot::unavailable();
        assert!(!g.available);
        assert!(g.utilization_percent.is_none());
        assert!(g.vram_usage_percent.is_none());
        assert!(g.temperature_celsius.is_none());
        assert!(g.power_draw_watts.is_none());
    }
}
