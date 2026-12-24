use crate::config::AppConfig;
use crate::intelligence::{OllamaStatus, spawn_ollama_poller};
use crate::telemetry::{
    self, Detail, TelemetryControls, TelemetrySnapshot, format_gib, format_opt_mib,
    format_opt_temp, format_opt_watts,
    plot::{HistoryRing, HistorySample},
    spawn_telemetry_loop, state,
};
use slint::{ComponentHandle, ModelRc, VecModel};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::runtime::Handle;
use tokio::sync::{Notify, watch};

slint::include_modules!();
mod chat;
#[cfg(any(test, feature = "demo"))]
mod demo;
mod desk;
mod files;
mod live;
mod mark;
mod preferences;
mod reveal;
mod tools;
mod tray;
mod venom;

/// What the user is looking at. Background work stops when nobody can see its result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct View {
    page: i32,
    visible: bool,
    mic: bool,
}

fn toast(app: &AppWindow, result: Result<String, String>) {
    let l = app.global::<Live>();
    l.set_can_undo(false);
    l.on_undo_clip(|| {});
    l.set_toast_error(result.is_err());
    l.set_toast(result.unwrap_or_else(|e| e).into());
    let id = l.get_toast_id().wrapping_add(1);
    l.set_toast_id(id);
    l.set_toast_open(true);
    // The matter takes part in what happened.
    let stage = app.global::<Stage>();
    if l.get_toast_error() {
        stage.set_winces(stage.get_winces().wrapping_add(1));
    } else {
        stage.set_cheers(stage.get_cheers().wrapping_add(1));
    }
    let time = Duration::from_secs(if l.get_toast_error() { 12 } else { 6 });
    let weak = app.as_weak();
    slint::Timer::single_shot(time, move || {
        if let Some(app) = weak.upgrade() {
            let l = app.global::<Live>();
            if l.get_toast_id() == id {
                l.set_toast_open(false);
                l.on_undo_clip(|| {});
            }
        }
    });
}

/// Says when a copy of the deleted secret remains in a damaged settings file.
fn removed(what: &str) -> String {
    match AppConfig::backup() {
        Some(copy) => crate::tr!("{}. Копия осталась в {}", what, copy.display()),
        None => what.into(),
    }
}

fn model<T: Clone + 'static>(rows: impl IntoIterator<Item = T>) -> ModelRc<T> {
    Rc::new(VecModel::from_iter(rows)).into()
}

/// Writes rows into the existing model so lists keep their scroll position and only changed
/// rows are laid out again.
fn update_rows<T: Clone + PartialEq + 'static>(
    current: ModelRc<T>,
    rows: Vec<T>,
    replace: impl FnOnce(ModelRc<T>),
) {
    use slint::Model;
    if current.row_count() != rows.len() {
        return replace(model(rows));
    }
    for (i, row) in rows.into_iter().enumerate() {
        if current.row_data(i).as_ref() != Some(&row) {
            current.set_row_data(i, row);
        }
    }
}

fn show_telemetry(app: &AppWindow, snap: &TelemetrySnapshot) {
    let t = app.global::<Telemetry>();
    let percent = |v: Option<f32>| v.filter(|v| v.is_finite()).unwrap_or(-1.0);
    let amount = |used: u64, total: u64| {
        crate::tr!(
            "{} из {}",
            format_gib(used).trim_end_matches(crate::lang::t(" ГБ")),
            format_gib(total)
        )
    };

    t.set_cpu(percent(snap.cpu.total_usage_percent));
    t.set_cpu_model(snap.cpu.model_name.clone().into());
    t.set_cpu_cores_text(
        crate::tr!(
            "Ядер: {}, потоков: {}",
            snap.cpu.physical_cores,
            snap.cpu.logical_cores
        )
        .into(),
    );
    t.set_cpu_temp(format_opt_temp(snap.cpu.temperature_celsius).into());
    t.set_cpu_freq(
        snap.cpu
            .average_frequency_mhz
            .map_or("—".into(), |mhz| {
                crate::tr!("{} ГГц", telemetry::format_number(mhz as f64 / 1000.0))
            })
            .into(),
    );
    let cores = snap.cpu.cores.iter().map(|c| Core {
        label: c.index.to_string().into(),
        usage: percent(c.usage_percent),
    });
    update_rows(t.get_cores(), cores.collect(), |m| t.set_cores(m));

    t.set_has_gpu(snap.gpu.available);
    t.set_gpu(percent(snap.gpu.utilization_percent));
    t.set_gpu_name(snap.gpu.name.trim_start_matches("NVIDIA ").into());
    t.set_gpu_temp(format_opt_temp(snap.gpu.temperature_celsius).into());
    t.set_gpu_power(format_opt_watts(snap.gpu.power_draw_watts, None).into());
    t.set_vram(percent(snap.gpu.vram_usage_percent));
    t.set_vram_text(
        match (snap.gpu.vram_used_bytes, snap.gpu.vram_total_bytes) {
            (Some(used), Some(total)) => amount(used, total),
            _ => "—".into(),
        }
        .into(),
    );

    t.set_ram(percent(snap.memory.usage_percent));
    t.set_ram_text(amount(snap.memory.used_bytes, snap.memory.total_bytes).into());
    t.set_swap_text(
        if snap.memory.swap_used_bytes > 0 {
            crate::tr!("Подкачка {}", format_gib(snap.memory.swap_used_bytes))
        } else {
            String::new()
        }
        .into(),
    );
    t.set_self_memory(format_opt_mib(snap.memory.self_rss_mib).into());

    t.set_disk(percent(snap.primary_disk_usage()));
    let disks = snap.storage.iter().map(|d| Storage {
        mount: d.mount_point.clone().into(),
        fs: d.fs_type.clone().into(),
        usage: percent(d.usage_percent),
        capacity: amount(d.used_bytes, d.total_bytes).into(),
    });
    let disks: Vec<_> = disks.collect();
    t.set_disk_text(
        disks
            .first()
            .map_or("—".into(), |d: &Storage| d.capacity.clone()),
    );
    update_rows(t.get_disks(), disks, |m| t.set_disks(m));

    if !snap.processes.is_empty() {
        let rows = snap.processes.iter().map(|p| Process {
            name: p.name.clone().into(),
            pid: p.pid.to_string().into(),
            cpu: p
                .cpu_percent
                .map_or("—".into(), |v| {
                    format!("{}%", telemetry::format_number(v.into()))
                })
                .into(),
            memory: telemetry::format_size((p.rss_mib * 1024.0 * 1024.0) as u64).into(),
        });
        update_rows(t.get_processes(), rows.collect(), |m| t.set_processes(m));
    }
    t.set_uptime(telemetry::uptime_label().into());
    t.set_clock(telemetry::local_datetime_label().into());
    let before = STATE.get();
    let (now, note) = state::judge(before, &state::Readings::of(snap));
    STATE.set(now);
    t.set_state(now.word().into());
    t.set_state_note(note.into());
    t.set_ready(true);
}

/// A load that lasts is marked beside the sections. With the window out of sight the word goes to
/// the notifications instead, at most once in ten minutes.
fn show_strain(app: &AppWindow, rt: &Handle, part: Option<telemetry::strain::Part>) {
    use telemetry::strain::Part;
    if cfg!(feature = "demo") {
        return;
    }
    let l = app.global::<Live>();
    l.set_strain(part.map_or(0, |p| p as i32));
    let seen = UI.with(|ui| ui.borrow().as_ref().is_none_or(|ui| ui.1.borrow().visible));
    let recently = NOTIFIED
        .get()
        .is_some_and(|at| at.elapsed() < Duration::from_secs(600));
    let Some(part) = part.filter(|_| l.get_alert() && !seen && !recently) else {
        return;
    };
    NOTIFIED.set(Some(std::time::Instant::now()));
    let text = crate::lang::t(match part {
        Part::Cpu => "Процессор занят больше минуты",
        Part::Gpu => "Видеокарта занята больше минуты",
        Part::Ram => "Память почти заполнена больше минуты",
    });
    let (weak, rt) = (app.as_weak(), rt.clone());
    rt.clone().spawn(async move {
        if crate::automations::offer(text, crate::lang::t("Открыть монитор")).await {
            let _ = weak.upgrade_in_event_loop(move |app| {
                app.global::<Live>().set_lead(part as i32 - 1);
                app.set_active_page(2);
                tray::open(&app, &rt);
            });
        }
    });
}

fn series(index: i32) -> fn(&HistorySample) -> Option<f32> {
    match index {
        0 => |s| s.cpu,
        1 => |s| s.gpu,
        _ => |s| s.ram,
    }
}

/// Lets the chart ask for its path at the size it is drawn at.
fn wire_plot(app: &AppWindow) -> Rc<RefCell<HistoryRing>> {
    let history = Rc::new(RefCell::new(HistoryRing::new(60)));
    let source = history.clone();
    app.global::<Telemetry>()
        .on_plot(move |index, area, w, h, _tick| {
            source.borrow().path(series(index), area, w, h).into()
        });
    app.global::<Stage>()
        .on_ruler(|count, major, w, h| ruler(count, major, w, h).into());
    mark::rest(app);
    let stage = app.global::<Stage>();
    stage.on_orbit(|part, w, h| orbit(part, w, h).into());
    stage.on_scramble(|text, phase, large| crate::lang::scramble(&text, phase, large).into());
    stage.on_bearing(|text| crate::lang::bearing(&text));
    stage.on_veil(|text, front| crate::lang::veil(&text, front).into());
    history
}

/// SVG path of `count` equal steps along `w`; every `major` mark is full height. The marks are
/// filled shapes: a stroked path would be shrunk by the width of its stroke.
fn ruler(count: i32, major: i32, w: f32, h: f32) -> String {
    use std::fmt::Write;
    let (count, major) = (count.clamp(1, 200), major.max(1));
    let mut out = String::new();
    for i in 0..=count {
        // Marks stay on whole pixels: a ruler with uneven lines looks broken.
        let x = ((w - 1.0).max(0.0) * i as f32 / count as f32).round();
        let top = if i % major == 0 { 0.0 } else { h * 0.45 };
        let _ = write!(out, "M{x} {top:.1} h1 V{h:.1} h-1 Z ");
    }
    out
}

/// Marks around an ellipse as filled shapes, from the lower left clockwise over 270 degrees, up to
/// the given part of them. The ring lies in space, so its near side is cut a little heavier.
fn orbit(part: f32, w: f32, h: f32) -> String {
    use std::fmt::Write;
    const MARKS: i32 = 100;
    let mut out = String::new();
    for i in 0..=(MARKS as f32 * part.clamp(0.0, 1.0) + 0.001) as i32 {
        let way = (135.0 + 2.7 * i as f32).to_radians();
        let (s, c) = way.sin_cos();
        let near = 1.0 + 0.35 * s;
        let deep = match i {
            i if i % 25 == 0 => 0.115,
            i if i % 5 == 0 => 0.075,
            _ => 0.042,
        };
        let point = |r: f32, across: f32| {
            let x = w * 0.5 * (1.0 + r * c) - across * s * (w / h.max(1.0)).min(1.6);
            let y = h * 0.5 * (1.0 + r * s) + across * c;
            format!("{x:.2} {y:.2}")
        };
        let half = (if i % 25 == 0 { 0.95 } else { 0.55 }) * near * (w / 540.0).max(0.8);
        let (outer, inner) = (1.0, 1.0 - deep * near);
        let _ = write!(
            out,
            "M{} L{} L{} L{} Z ",
            point(outer, -half),
            point(outer, half),
            point(inner, half),
            point(inner, -half)
        );
    }
    out
}

fn span_label(interval_ms: u64) -> String {
    match interval_ms * 60 / 1000 {
        s if s < 60 => crate::tr!("{} с", s),
        s => crate::tr!("{} мин", s / 60),
    }
}

/// Ends the process without exit handlers: the graphics driver's one waits for a lock that the
/// window thread holds while the compositor is silent.
fn leave() -> ! {
    // SAFETY: `_exit` takes no pointers and does not return; settings are already on disk.
    unsafe { libc::_exit(0) }
}

/// How the process was started.
#[derive(Default)]
pub struct Launch {
    /// Start in the tray without opening the window.
    pub hidden: bool,
    /// Lock file of the only window. Gets the process number once `SIGUSR1` is understood:
    /// a second copy sends it to have this window shown.
    pub lock: Option<std::fs::File>,
}

pub fn run_app(
    runtime: tokio::runtime::Handle,
    Launch { hidden, lock }: Launch,
) -> Result<(), slint::PlatformError> {
    let path = AppConfig::default_path();
    let damaged = path.as_deref().is_some_and(AppConfig::damaged);
    let config = Arc::new(Mutex::new(AppConfig::load()));
    let app = AppWindow::new()?;
    // Hyprland rules, taskbars and the .desktop file find the window by this name.
    slint::set_xdg_app_id("nexus-desktop")?;
    let l = app.global::<Live>();
    let t = app.global::<Telemetry>();

    let interval = config.lock().unwrap().refresh_interval_ms;
    l.set_version(env!("CARGO_PKG_VERSION").into());
    l.set_config_path(path.map_or("—".into(), |p| p.display().to_string()).into());
    t.set_os(telemetry::os_kernel_label().into());
    t.set_uptime(telemetry::uptime_label().into());
    t.set_clock(telemetry::local_datetime_label().into());
    t.set_span(span_label(interval).into());
    let history = wire_plot(&app);

    let controls = TelemetryControls::new(interval);
    let models = Arc::new(Notify::new());
    let (view, view_rx) = watch::channel(View {
        page: 0,
        visible: true,
        mic: false,
    });
    let view = Rc::new(view);

    let controls_for_tray = controls.clone();
    let smoke = std::env::var_os("NEXUS_SMOKE_EXIT_MS");
    let normal_run = smoke.is_none();
    // The demo shows invented values and must never write them over the real ones.
    let save: fn(&AppConfig) -> std::io::Result<()> = if cfg!(feature = "demo") {
        |_| Ok(())
    } else {
        AppConfig::save
    };
    preferences::wire(&app, config.clone(), controls.clone(), save);
    live::profiles(&app, config.clone(), save);
    let shutdown = Arc::new(Mutex::new(smoke.is_none().then(|| {
        live::connect(&app, &runtime, models.clone(), config.clone(), view_rx)
    })));

    // Everything that was put into words here is said again in the other language.
    let weak = app.as_weak();
    let (cfg, sensors, assistants, rt) = (
        config.clone(),
        controls.clone(),
        models.clone(),
        runtime.clone(),
    );
    l.on_respeak(move || {
        let Some(app) = weak.upgrade() else { return };
        let cfg = cfg.lock().unwrap().clone();
        live::show_profiles(&app, &cfg);
        live::show_tools(&app, &rt);
        app.global::<Telemetry>()
            .set_span(span_label(cfg.refresh_interval_ms).into());
        sensors.force_refresh.notify_one();
        assistants.notify_one();
        tray::respeak();
        // A paused reading is not sent again, so the last one is said once more.
        if let Some(snap) = LAST.with_borrow(Clone::clone) {
            show_telemetry(&app, &snap);
        }
        app.global::<Live>().set_chat_state("".into());
        #[cfg(feature = "demo")]
        demo::fill(&app);
    });

    let page_view = view.clone();
    let page_controls = controls.clone();
    l.on_page(move |page| {
        page_view.send_modify(|v| v.page = page);
        set_detail(&page_controls, *page_view.borrow());
    });
    let page_controls = controls.clone();
    l.on_rank(move |by_memory| {
        page_controls.by_memory.store(by_memory, Ordering::Relaxed);
        page_controls.force_refresh.notify_one();
    });
    let mic_view = view.clone();
    let weak = app.as_weak();
    l.on_set_mic_mode(move |mic| {
        if let Some(app) = weak.upgrade() {
            app.global::<Live>().set_mic_mode(mic);
        }
        mic_view.send_modify(|v| v.mic = mic);
    });
    app.set_active_page(l.get_startup());
    l.invoke_page(l.get_startup());

    // A window on another workspace gets no frames. If nothing was drawn between two samples,
    // nobody sees it; the next drawn frame switches everything back on.
    let frames = Arc::new(AtomicU64::new(0));
    let watched = {
        let (frames, view, controls) = (frames.clone(), view.clone(), controls.clone());
        let weak = app.as_weak();
        let mut matter = None;
        app.window()
            .set_rendering_notifier(move |state, api| match state {
                slint::RenderingState::RenderingSetup => {
                    matter = venom::Venom::new(api);
                    if let Some(app) = weak.upgrade() {
                        app.global::<Stage>().set_room(matter.is_some());
                    }
                }
                slint::RenderingState::BeforeRendering => {
                    if let (Some(matter), Some(app)) = (&mut matter, weak.upgrade()) {
                        matter.before(&app);
                    }
                }
                slint::RenderingState::AfterRendering => {
                    frames.fetch_add(1, Ordering::Relaxed);
                    if !view.borrow().visible {
                        view.send_modify(|v| v.visible = true);
                        set_detail(&controls, *view.borrow());
                        controls.force_refresh.notify_one();
                    }
                }
                slint::RenderingState::RenderingTeardown => {
                    matter = None;
                    if let Some(app) = weak.upgrade() {
                        let stage = app.global::<Stage>();
                        // The textures die with the context; the interface must not keep them.
                        stage.set_live(false);
                        stage.set_room(false);
                        stage.set_matter(slint::Image::default());
                    }
                }
                _ => {}
            })
            .is_ok()
    };
    {
        let weak = app.as_weak();
        let shared = Rc::new((
            history,
            view.clone(),
            controls.clone(),
            RefCell::new(u64::MAX),
        ));
        UI.with(|ui| *ui.borrow_mut() = Some(shared));
        let (strained, rt) = (app.as_weak(), runtime.clone());
        let on_strain = move |part: Option<telemetry::strain::Part>| {
            let rt = rt.clone();
            let _ = strained.upgrade_in_event_loop(move |app| show_strain(&app, &rt, part));
        };
        let on_snapshot = move |snap: TelemetrySnapshot| {
            let drawn = frames.load(Ordering::Relaxed);
            let _ = weak.upgrade_in_event_loop(move |app| {
                let Some(shared) = UI.with(|ui| ui.borrow().clone()) else {
                    return;
                };
                let (history, view, controls, last) = &*shared;
                if watched && last.replace(drawn) == drawn {
                    view.send_modify(|v| v.visible = false);
                    set_detail(controls, *view.borrow());
                }
                if app.global::<Live>().get_paused() || cfg!(feature = "demo") {
                    return;
                }
                *history.borrow_mut() = snap.history.clone();
                show_telemetry(&app, &snap);
                LAST.set(Some(snap));
                let t = app.global::<Telemetry>();
                t.set_tick(t.get_tick().wrapping_add(1));
                app.window().request_redraw();
            });
        };
        spawn_telemetry_loop(&runtime, controls, on_snapshot, on_strain);
    }

    #[cfg(feature = "demo")]
    demo::listen(&app);

    if smoke.is_none() {
        let weak = app.as_weak();
        spawn_ollama_poller(&runtime, models, move |status| {
            let _ = weak.upgrade_in_event_loop(move |app| chat::show_models(&app, &status));
        });
    }
    if let Some(ms) = smoke.and_then(|v| v.to_str()?.parse::<u64>().ok()) {
        slint::Timer::single_shot(Duration::from_millis(ms), || {
            let _ = slint::quit_event_loop();
        });
    }
    if damaged {
        toast(
            &app,
            Err(crate::lang::t("Файл настроек повреждён, действуют настройки по умолчанию. При сохранении старый файл останется рядом").into()),
        );
    }

    if normal_run {
        let (view, controls) = (view.clone(), controls_for_tray);
        tray::wire(&app, &runtime, config.clone(), move || {
            view.send_modify(|v| v.visible = false);
            set_detail(&controls, *view.borrow());
        });
    }

    // Logging out sends SIGTERM; leave through the event loop so system changes are undone.
    let weak = app.as_weak();
    let pending = shutdown.clone();
    runtime.spawn(async move {
        use tokio::signal::unix::{SignalKind, signal};
        let (Ok(mut term), Ok(mut int), Ok(mut show)) = (
            signal(SignalKind::terminate()),
            signal(SignalKind::interrupt()),
            signal(SignalKind::user_defined1()),
        ) else {
            return;
        };
        let mut lock = lock;
        if let Some(file) = &mut lock {
            use std::io::Write;
            let _ = file
                .set_len(0)
                .and_then(|()| write!(file, "{}", std::process::id()));
        }
        loop {
            tokio::select! {
                _ = term.recv() => break,
                _ = int.recv() => break,
                _ = show.recv() => {
                    let rt = Handle::current();
                    let _ = weak.upgrade_in_event_loop(move |app| tray::open(&app, &rt));
                }
            }
        }
        let _ = weak.upgrade_in_event_loop(|app| {
            let _ = app.hide();
            let _ = slint::quit_event_loop();
        });
        // With the screen off the UI thread sleeps until the next frame, which may never come.
        tokio::time::sleep(Duration::from_secs(2)).await;
        let rest = pending.lock().unwrap().take();
        if let Some(shutdown) = rest {
            shutdown.finish().await;
            leave();
        }
    });

    let result = if hidden && normal_run {
        tray::open_without_icon(&app, &runtime);
        Ok(())
    } else {
        app.show()
    }
    .and_then(|()| slint::run_event_loop_until_quit());
    let _ = app.hide();
    tray::remove();
    UI.with(|ui| ui.borrow_mut().take());
    let rest = shutdown.lock().unwrap().take();
    if let Some(shutdown) = rest {
        runtime.block_on(shutdown.finish());
    } else if normal_run {
        // The signal task is undoing system changes right now and ends the process itself.
        std::thread::sleep(Duration::from_secs(15));
    }
    if normal_run {
        // Closing the window talks to the compositor, which may no longer answer. Everything
        // that matters is already undone, so do not stay in memory because of that.
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(2));
            leave();
        });
    }
    result
}

type Shared = (
    Rc<RefCell<HistoryRing>>,
    Rc<watch::Sender<View>>,
    Arc<TelemetryControls>,
    RefCell<u64>,
);
thread_local! {
    /// UI-thread state for samples that arrive from the telemetry task.
    static UI: RefCell<Option<Rc<Shared>>> = const { RefCell::new(None) };
    /// The last readings on screen, to say them again in another language.
    static LAST: RefCell<Option<telemetry::TelemetrySnapshot>> = const { RefCell::new(None) };
    /// When a load was last put into the notifications.
    static NOTIFIED: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
    /// The word on screen: leaving a state takes more than entering it.
    static STATE: std::cell::Cell<state::State> = const { std::cell::Cell::new(state::State::Unknown) };
}

fn set_detail(controls: &TelemetryControls, view: View) {
    let detail = match (view.visible, view.page) {
        (false, _) => Detail::History,
        (true, 2 | 3) => Detail::Processes,
        _ => Detail::Sensors,
    };
    if controls.detail.swap(detail as u8, Ordering::Relaxed) < detail as u8 {
        controls.force_refresh.notify_one();
    }
}
