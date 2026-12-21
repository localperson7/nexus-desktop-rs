use crate::config::AppConfig;
use crate::intelligence::{OllamaStatus, spawn_ollama_poller};
use crate::telemetry::plot::{
    HistoryRing, PlotPalette, render_history_plot_phase_with_palette,
    render_history_plot_with_palette,
};
use crate::telemetry::{
    TelemetryControls, TelemetrySnapshot, format_gib, format_opt_mib, format_opt_percent,
    format_opt_temp, format_opt_watts, spawn_telemetry_loop,
};
use slint::{ComponentHandle, Image, ModelRc, Timer, TimerMode, VecModel};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

slint::include_modules!();
mod live;
mod preferences;
mod tools;

thread_local! {
    static UI_PLOT_ANIMATOR: RefCell<Option<Rc<RefCell<PlotAnimator>>>> = const { RefCell::new(None) };
}

struct PlotAnimator {
    timer: Timer,
    ring: HistoryRing,
    show_gpu: bool,
    started_at: Instant,
}

fn plot_palette_from_window(window: &AppWindow) -> PlotPalette {
    let t = window.global::<Theme>();
    let c = t.get_chart_cpu();
    let g = t.get_chart_gpu();
    let r = t.get_chart_ram();
    PlotPalette::from_theme(
        [c.red(), c.green(), c.blue()],
        [g.red(), g.green(), g.blue()],
        [r.red(), r.green(), r.blue()],
        t.get_light(),
    )
}

pub(super) fn refresh_plot_theme(window: &AppWindow) {
    UI_PLOT_ANIMATOR.with(|slot| {
        if let Some(anim) = slot.borrow().as_ref() {
            PlotAnimator::snap_now(anim, window);
        }
    });
}

impl PlotAnimator {
    const SWEEP_MS: f32 = 220.0;

    fn new() -> Rc<RefCell<Self>> {
        Rc::new(RefCell::new(Self {
            timer: Timer::default(),
            ring: HistoryRing::new(60),
            show_gpu: false,
            started_at: Instant::now(),
        }))
    }

    fn snap_now(animator: &Rc<RefCell<Self>>, window: &AppWindow) {
        let st = animator.borrow();
        st.timer.stop();
        let palette = plot_palette_from_window(window);
        let buf = render_history_plot_with_palette(&st.ring, 720, 220, st.show_gpu, palette);
        window.set_history_image(Image::from_rgba8(buf));
    }

    fn start_or_snap(
        animator: &Rc<RefCell<Self>>,
        window: &AppWindow,
        ring: HistoryRing,
        show_gpu: bool,
    ) {
        let reduced = window.global::<Theme>().get_reduced_motion();
        let can_animate = !reduced && ring.samples().len() >= 2;
        let palette = plot_palette_from_window(window);
        {
            let mut st = animator.borrow_mut();
            st.timer.stop();
            st.ring = ring;
            st.show_gpu = show_gpu;
            st.started_at = Instant::now();
            let initial_phase = if can_animate { 0.0 } else { 1.0 };
            let buf = render_history_plot_phase_with_palette(
                &st.ring,
                720,
                220,
                st.show_gpu,
                initial_phase,
                palette,
            );
            window.set_history_image(Image::from_rgba8(buf));
        }

        if !can_animate {
            return;
        }

        let weak = window.as_weak();
        let anim_ref = Rc::clone(animator);
        animator
            .borrow()
            .timer
            .start(TimerMode::Repeated, Duration::from_millis(16), move || {
                let Some(win) = weak.upgrade() else {
                    anim_ref.borrow().timer.stop();
                    return;
                };
                let reduced_now = win.global::<Theme>().get_reduced_motion();
                let pal_now = plot_palette_from_window(&win);
                let (buf, done) = {
                    let st = anim_ref.borrow();
                    let elapsed = st.started_at.elapsed().as_secs_f32() * 1000.0;
                    let phase = if reduced_now {
                        1.0
                    } else {
                        (elapsed / Self::SWEEP_MS).clamp(0.0, 1.0)
                    };
                    (
                        render_history_plot_phase_with_palette(
                            &st.ring,
                            720,
                            220,
                            st.show_gpu,
                            phase,
                            pal_now,
                        ),
                        phase >= 1.0,
                    )
                };
                win.set_history_image(Image::from_rgba8(buf));
                if done {
                    anim_ref.borrow().timer.stop();
                }
            });
    }
}

pub fn apply_telemetry_metrics(app: &AppWindow, snap: &TelemetrySnapshot) {
    app.set_monitoring_active(snap.active);

    // CPU
    app.set_cpu_usage(snap.cpu.total_usage_percent.unwrap_or(-1.0));
    app.set_cpu_usage_text(format_opt_percent(snap.cpu.total_usage_percent).into());
    app.set_cpu_model(snap.cpu.model_name.clone().into());
    app.set_cpu_temp_text(format_opt_temp(snap.cpu.temperature_celsius).into());
    let freq_text = snap
        .cpu
        .average_frequency_mhz
        .map(|mhz| format!("{:.2} ГГц", mhz as f64 / 1000.0))
        .unwrap_or_else(|| "—".to_string());
    app.set_cpu_freq_text(freq_text.clone().into());
    app.set_cpu_meta_text(
        format!(
            "{} ядер / {} потоков · {}",
            snap.cpu.physical_cores, snap.cpu.logical_cores, freq_text
        )
        .into(),
    );

    let core_rows: Vec<CoreReading> = snap
        .cpu
        .cores
        .iter()
        .map(|c| CoreReading {
            label: format!("C{}", c.index).into(),
            usage: c.usage_percent.unwrap_or(-1.0),
            usage_text: format_opt_percent(c.usage_percent).into(),
        })
        .collect();
    app.set_cpu_cores(ModelRc::from(Rc::new(VecModel::from(core_rows))));

    // GPU (NVML with honest "—" fallback)
    app.set_gpu_available(snap.gpu.available);
    app.set_gpu_usage(snap.gpu.utilization_percent.unwrap_or(-1.0));
    app.set_gpu_usage_text(format_opt_percent(snap.gpu.utilization_percent).into());
    app.set_gpu_name(snap.gpu.name.clone().into());
    app.set_gpu_temp_text(format_opt_temp(snap.gpu.temperature_celsius).into());
    app.set_gpu_power_text(
        format_opt_watts(snap.gpu.power_draw_watts, snap.gpu.power_limit_watts).into(),
    );
    let vram_text = match (snap.gpu.vram_used_bytes, snap.gpu.vram_total_bytes) {
        (Some(u), Some(t)) => format!("{} / {}", format_gib(u), format_gib(t)),
        _ => "—".to_string(),
    };
    app.set_gpu_vram_text(vram_text.into());

    // Memory & NEXUS own RSS (/proc/self/statm)
    app.set_ram_usage(snap.memory.usage_percent.unwrap_or(-1.0));
    app.set_ram_usage_text(format_opt_percent(snap.memory.usage_percent).into());
    let ram_avail = snap.memory.total_bytes.saturating_sub(snap.memory.used_bytes);
    app.set_ram_total_text(format!("{} Установлено", format_gib(snap.memory.total_bytes)).into());
    app.set_ram_detail_text(
        format!(
            "Используется: {} • Доступно: {}",
            format_gib(snap.memory.used_bytes),
            format_gib(ram_avail)
        )
        .into(),
    );
    app.set_uptime_text(crate::telemetry::uptime_label().into());
    app.set_date_time_text(crate::telemetry::local_datetime_label().into());
    let swap_text = if snap.memory.swap_total_bytes > 0 {
        format!(
            "Swap: {} / {}",
            format_gib(snap.memory.swap_used_bytes),
            format_gib(snap.memory.swap_total_bytes)
        )
    } else {
        "Swap: —".to_string()
    };
    app.set_swap_detail_text(swap_text.into());
    app.set_self_rss_text(format_opt_mib(snap.memory.self_rss_mib).into());

    // Storage
    let primary_disk = snap.primary_disk_usage();
    app.set_disk_usage(primary_disk.unwrap_or(-1.0));
    app.set_disk_usage_text(format_opt_percent(primary_disk).into());
    let disk_detail = snap
        .storage
        .first()
        .map(|d| {
            format!(
                "{} / {}",
                format_gib(d.used_bytes),
                format_gib(d.total_bytes)
            )
        })
        .unwrap_or_else(|| "—".to_string());
    app.set_disk_detail_text(disk_detail.into());

    let storage_rows: Vec<StorageItem> = snap
        .storage
        .iter()
        .map(|d| StorageItem {
            mount: d.mount_point.clone().into(),
            device: d.device.clone().into(),
            fs_type: d.fs_type.clone().into(),
            usage: d.usage_percent.unwrap_or(-1.0),
            usage_text: format_opt_percent(d.usage_percent).into(),
            capacity_text: format!(
                "{} / {}",
                format_gib(d.used_bytes),
                format_gib(d.total_bytes)
            )
            .into(),
        })
        .collect();
    app.set_storage_items(ModelRc::from(Rc::new(VecModel::from(storage_rows))));

    // Processes
    let proc_rows: Vec<ProcessRow> = snap
        .processes
        .iter()
        .map(|p| ProcessRow {
            pid: p.pid.to_string().into(),
            name: p.name.clone().into(),
            cpu_usage: p.cpu_percent.unwrap_or(-1.0),
            cpu_text: format_opt_percent(p.cpu_percent).into(),
            rss_text: format!("{:.0} MiB", p.rss_mib).into(),
        })
        .collect();
    app.set_processes(ModelRc::from(Rc::new(VecModel::from(proc_rows))));
}

pub fn apply_telemetry(app: &AppWindow, snap: &TelemetrySnapshot) {
    apply_telemetry_metrics(app, snap);
    let palette = plot_palette_from_window(app);
    let buf = render_history_plot_with_palette(&snap.history, 720, 220, snap.gpu.available, palette);
    app.set_history_image(Image::from_rgba8(buf));
}

pub fn apply_ollama_status(app: &AppWindow, status: &OllamaStatus) {
    app.set_ollama_available(status.available);
    preferences::models(app, status);
    app.global::<Live>()
        .set_no_models(status.available && status.models.is_empty());
    app.set_ollama_status_text(status.short_label().into());

    let summary = if !status.available {
        "Сервер не отвечает на 127.0.0.1:11434".to_string()
    } else if status.models.is_empty() {
        "Сервер онлайн · локальные модели не установлены".to_string()
    } else {
        format!("Установлены модели: {}", status.models.join(", "))
    };
    app.set_ollama_models_summary(summary.into());
}

pub fn run_app(runtime_handle: tokio::runtime::Handle) -> Result<(), slint::PlatformError> {
    let config = Arc::new(Mutex::new(AppConfig::load()));
    let app = AppWindow::new()?;

    // Initialize UI from persisted config
    {
        let cfg = config.lock().expect("config lock");
        app.global::<Theme>().set_reduced_motion(cfg.reduced_motion);
        app.set_active_profile(cfg.active_profile.clone().into());
        app.set_refresh_interval_ms(cfg.refresh_interval_ms as i32);
    }
    app.set_app_version("1.0.0".into());
    app.set_os_kernel_text(crate::telemetry::os_kernel_label().into());
    app.set_uptime_text(crate::telemetry::uptime_label().into());
    app.set_date_time_text(crate::telemetry::local_datetime_label().into());
    let default_user = std::env::var("USER")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|s| {
            let mut ch = s.chars();
            match ch.next() {
                Some(first) => first.to_uppercase().collect::<String>() + ch.as_str(),
                None => s,
            }
        })
        .unwrap_or_else(|| "Пользователь".to_string());
    app.global::<Theme>().set_user_name(default_user.into());
    app.set_config_path(
        AppConfig::default_path()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "—".to_string())
            .into(),
    );

    // Seed initial empty plot image so frame 0 already shows crisp technical gridlines
    let plot_animator = PlotAnimator::new();
    UI_PLOT_ANIMATOR.with(|slot| {
        *slot.borrow_mut() = Some(Rc::clone(&plot_animator));
    });
    let initial_plot = render_history_plot_with_palette(
        &HistoryRing::new(60),
        720,
        220,
        false,
        plot_palette_from_window(&app),
    );
    app.set_history_image(Image::from_rgba8(initial_plot));

    {
        let weak = app.as_weak();
        app.on_theme_changed(move || {
            if let Some(window) = weak.upgrade() {
                refresh_plot_theme(&window);
            }
        });
    }

    let initial_interval = config.lock().expect("config lock").refresh_interval_ms;
    let controls = TelemetryControls::new(initial_interval);
    let ollama_notify = Arc::new(Notify::new());

    // Wire UI callbacks
    {
        let controls = Arc::clone(&controls);
        let weak = app.as_weak();
        app.on_toggle_monitoring(move || {
            let prev = controls.active.load(Ordering::Relaxed);
            let next = !prev;
            controls.active.store(next, Ordering::Relaxed);
            controls.force_refresh.notify_one();
            if let Some(window) = weak.upgrade() {
                window.set_monitoring_active(next);
            }
        });
    }

    {
        let controls = Arc::clone(&controls);
        app.on_force_refresh(move || {
            controls.force_refresh.notify_one();
        });
    }

    {
        let ollama_notify = Arc::clone(&ollama_notify);
        app.on_refresh_ollama(move || {
            ollama_notify.notify_one();
        });
    }

    let smoke = std::env::var_os("NEXUS_SMOKE_EXIT_MS").is_some();
    live::profiles(&app, config.clone(), AppConfig::save);
    preferences::wire(&app, config.clone(), AppConfig::save);
    let shutdown = (!smoke)
        .then(|| live::connect(&app, &runtime_handle, ollama_notify.clone(), config.clone()));
    app.set_active_page(app.global::<Live>().get_startup());

    {
        let config = Arc::clone(&config);
        let weak = app.as_weak();
        let plot_anim = Rc::clone(&plot_animator);
        app.on_set_reduced_motion(move |enabled: bool| {
            if let Some(window) = weak.upgrade() {
                let mut cfg = config.lock().unwrap();
                let mut next = cfg.clone();
                next.reduced_motion = enabled;
                if let Err(e) = next.save() {
                    window
                        .global::<Theme>()
                        .set_reduced_motion(cfg.reduced_motion);
                    window
                        .global::<Live>()
                        .set_feedback(format!("Не сохранено: {e}").into());
                    return;
                }
                *cfg = next;
                window.global::<Theme>().set_reduced_motion(enabled);
                if enabled {
                    PlotAnimator::snap_now(&plot_anim, &window);
                }
            }
        });
    }

    {
        let config = Arc::clone(&config);
        let controls = Arc::clone(&controls);
        let weak = app.as_weak();
        app.on_set_refresh_interval(move |ms: i32| {
            let clamped = (ms as u64).clamp(500, 5000);
            if let Some(window) = weak.upgrade() {
                let mut cfg = config.lock().unwrap();
                let mut next = cfg.clone();
                next.refresh_interval_ms = clamped;
                if let Err(e) = next.save() {
                    window
                        .global::<Live>()
                        .set_feedback(format!("Не сохранено: {e}").into());
                    return;
                }
                *cfg = next;
                controls.interval_ms.store(clamped, Ordering::Relaxed);
                controls.force_refresh.notify_one();
                window.set_refresh_interval_ms(clamped as i32);
            }
        });
    }

    // Spawn non-blocking Tokio telemetry loop pushing updates via Weak::upgrade_in_event_loop
    {
        let weak = app.as_weak();
        spawn_telemetry_loop(&runtime_handle, Arc::clone(&controls), move |snapshot| {
            let _ = weak.upgrade_in_event_loop(move |window| {
                apply_telemetry_metrics(&window, &snapshot);
                UI_PLOT_ANIMATOR.with(|slot| {
                    if let Some(anim) = slot.borrow().as_ref() {
                        PlotAnimator::start_or_snap(
                            anim,
                            &window,
                            snapshot.history,
                            snapshot.gpu.available,
                        );
                    }
                });
            });
        });
    }

    // Spawn non-blocking Ollama loopback status poller
    if !smoke {
        let weak = app.as_weak();
        spawn_ollama_poller(&runtime_handle, Arc::clone(&ollama_notify), move |status| {
            let _ = weak.upgrade_in_event_loop(move |window| {
                apply_ollama_status(&window, &status);
            });
        });
    }

    // Optional isolated smoke-test exit timer (used only when NEXUS_SMOKE_EXIT_MS is explicitly set)
    if let Ok(ms_str) = std::env::var("NEXUS_SMOKE_EXIT_MS")
        && let Ok(ms) = ms_str.parse::<u64>()
    {
        slint::Timer::single_shot(std::time::Duration::from_millis(ms), || {
            let _ = slint::quit_event_loop();
        });
    }

    let result = app.run();
    if let Some((stop, worker)) = shutdown {
        let _ = stop.send(());
        runtime_handle.block_on(async {
            if !matches!(
                tokio::time::timeout(std::time::Duration::from_secs(6), worker).await,
                Ok(Ok(()))
            ) {
                eprintln!("Не удалось подтвердить восстановление эффектов Hyprland");
            }
        });
    }
    plot_animator.borrow().timer.stop();
    UI_PLOT_ANIMATOR.with(|slot| {
        *slot.borrow_mut() = None;
    });
    result
}
