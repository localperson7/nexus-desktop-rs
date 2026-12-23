use sysinfo::{Components, System};

#[derive(Debug, Clone)]
pub struct CoreTelemetry {
    pub index: usize,
    pub usage_percent: Option<f32>,
    pub frequency_mhz: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct CpuSnapshot {
    pub model_name: String,
    pub physical_cores: usize,
    pub logical_cores: usize,
    pub total_usage_percent: Option<f32>,
    pub average_frequency_mhz: Option<u64>,
    pub temperature_celsius: Option<f32>,
    pub temp_sensor_label: String,
    pub cores: Vec<CoreTelemetry>,
}

impl CpuSnapshot {
    pub fn collect(system: &System, components: &Components, baseline_ready: bool) -> Self {
        let cpus = system.cpus();
        let logical_cores = cpus.len();
        let physical_cores = System::physical_core_count().unwrap_or(logical_cores);

        let model_name = cpus
            .first()
            .map(|c| c.brand().trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| crate::lang::t("Процессор").to_string());

        let total_usage_percent = if baseline_ready && logical_cores > 0 {
            let val = system.global_cpu_usage();
            if val.is_finite() {
                Some(val.clamp(0.0, 100.0))
            } else {
                None
            }
        } else {
            None
        };

        let mut freq_sum: u64 = 0;
        let mut freq_count: u64 = 0;
        let mut cores = Vec::with_capacity(logical_cores);

        for (index, cpu) in cpus.iter().enumerate() {
            let freq = cpu.frequency();
            let frequency_mhz = if freq > 0 {
                freq_sum = freq_sum.saturating_add(freq);
                freq_count += 1;
                Some(freq)
            } else {
                None
            };
            let usage_percent = if baseline_ready && cpu.usage().is_finite() {
                Some(cpu.usage().clamp(0.0, 100.0))
            } else {
                None
            };
            cores.push(CoreTelemetry {
                index,
                usage_percent,
                frequency_mhz,
            });
        }

        let average_frequency_mhz = freq_sum.checked_div(freq_count);

        let (temperature_celsius, temp_sensor_label) = pick_cpu_temperature(components);

        Self {
            model_name,
            physical_cores,
            logical_cores,
            total_usage_percent,
            average_frequency_mhz,
            temperature_celsius,
            temp_sensor_label,
            cores,
        }
    }
}

fn pick_cpu_temperature(components: &Components) -> (Option<f32>, String) {
    // Priority order for AMD Ryzen (k10temp Tctl/Tdie) and Intel (coretemp Package)
    const PRIORITIES: &[&str] = &["tctl", "tdie", "k10temp", "package", "coretemp", "cpu"];

    for pattern in PRIORITIES {
        for comp in components {
            let label = comp.label().to_lowercase();
            if label.contains(pattern)
                && let Some(temp) = comp.temperature()
                && temp.is_finite()
                && temp > 0.0
                && temp < 150.0
            {
                return (Some(temp), comp.label().to_string());
            }
        }
    }
    (None, String::new())
}
