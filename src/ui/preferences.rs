//! Appearance, start page, sensor interval and model settings.
use super::*;
use crate::{
    config::{AppConfig, Options},
    intelligence::byok,
};

/// Shows the saved options. The night profile borrows the neutral theme without saving it.
pub(super) fn apply(app: &AppWindow, cfg: &AppConfig) {
    let o = &cfg.options;
    let l = app.global::<Live>();
    let theme = app.global::<Theme>();
    let night = cfg.active_profile == "Ночной";
    theme.set_preset(if night { 3 } else { o.theme.clamp(0, 3) });
    theme.set_tint(if night { 5 } else { o.accent.clamp(0, 5) });
    theme.set_mode(o.mode.clamp(0, 2));
    theme.set_glow(o.glow.clamp(0, 100) as f32);
    theme.set_radius(o.radius.clamp(0, 20) as f32);
    theme.set_opacity(o.opacity.clamp(50, 100) as f32);
    theme.set_reduced_motion(cfg.motion_reduced());
    l.set_user_name(o.user_name.clone().into());
    l.set_startup(o.start.clamp(0, 8));
    l.set_keep_in_tray(o.tray);
    l.set_refresh_ms(cfg.refresh_interval_ms as i32);
    l.set_attach(o.context);
    l.set_include_processes(o.processes);
    l.set_cloud(o.cloud);
    l.set_cloud_ready(!o.key.is_empty() && !o.model.is_empty());
    l.set_endpoint(o.endpoint.clone().into());
    l.set_remote_model(o.model.clone().into());
}

pub(super) fn wire(
    app: &AppWindow,
    cfg: Arc<Mutex<AppConfig>>,
    controls: Arc<TelemetryControls>,
    persist: impl Fn(&AppConfig) -> std::io::Result<()> + Clone + 'static,
) {
    apply(app, &cfg.lock().unwrap());
    let l = app.global::<Live>();

    // Saves an edited copy; on failure the interface returns to what is really stored.
    let weak = app.as_weak();
    let update = move |edit: &dyn Fn(&mut AppConfig)| -> bool {
        let Some(app) = weak.upgrade() else {
            return false;
        };
        let mut current = cfg.lock().unwrap();
        let mut next = current.clone();
        edit(&mut next);
        let saved = persist(&next);
        if saved.is_ok() {
            *current = next;
        }
        apply(&app, &current);
        if let Err(e) = saved {
            toast(&app, Err(format!("Не удалось сохранить: {e}")));
            return false;
        }
        true
    };

    let weak = app.as_weak();
    let save = update.clone();
    l.on_save(move || {
        let Some(app) = weak.upgrade() else { return };
        save(&|c| read_options(&app, c));
    });

    let weak = app.as_weak();
    let save = update.clone();
    l.on_set_reduced_motion(move |reduced| {
        save(&|c| c.reduced_motion = reduced);
        if let Some(app) = weak.upgrade()
            && !reduced
            && app.global::<Theme>().get_reduced_motion()
        {
            let name = app.global::<Live>().get_active_profile();
            toast(&app, Err(format!("Профиль «{name}» работает без анимаций")));
        }
    });

    let weak = app.as_weak();
    let save = update.clone();
    let interval = controls.clone();
    l.on_set_refresh(move |ms| {
        let ms = (ms as u64).clamp(500, 5000);
        if save(&|c| c.refresh_interval_ms = ms) {
            interval.interval_ms.store(ms, Ordering::Relaxed);
            interval.force_refresh.notify_one();
            if let Some(app) = weak.upgrade() {
                app.global::<Telemetry>().set_span(span_label(ms).into());
            }
        }
    });

    let weak = app.as_weak();
    l.on_toggle_monitoring(move || {
        let Some(app) = weak.upgrade() else { return };
        let l = app.global::<Live>();
        let paused = !l.get_paused();
        l.set_paused(paused);
        controls.active.store(!paused, Ordering::Relaxed);
        controls.force_refresh.notify_one();
    });

    // Switching where questions go starts a new conversation: a local one must not reach the cloud.
    let weak = app.as_weak();
    let save = update.clone();
    l.on_set_cloud(move |cloud| {
        if save(&|c| c.options.cloud = cloud)
            && let Some(app) = weak.upgrade()
        {
            app.global::<Live>().invoke_clear_chat();
        }
    });
    let weak = app.as_weak();
    let save = update.clone();
    l.on_credentials(move |url, key, model| {
        let Some(app) = weak.upgrade() else { return };
        if let Err(e) = byok::endpoint(&url) {
            return toast(&app, Err(e));
        }
        // The saved key belongs to the saved server and is never offered to another one.
        if key.trim().is_empty() && url.trim() != app.global::<Live>().get_endpoint().as_str() {
            return toast(&app, Err("Для нового адреса введите ключ заново".into()));
        }
        if save(&|c| {
            c.options.endpoint = url.trim().into();
            if !key.trim().is_empty() {
                c.options.key = key.trim().into();
            }
            c.options.model = model.trim().into();
        }) {
            app.global::<Live>().invoke_clear_chat();
            toast(&app, Ok("Ключ и модель сохранены".into()));
        }
    });
    let weak = app.as_weak();
    let save = update.clone();
    l.on_forget(move || {
        if save(&|c| {
            c.options.key.clear();
            c.options.cloud = false;
        }) && let Some(app) = weak.upgrade()
        {
            app.global::<Live>().invoke_clear_chat();
            toast(&app, Ok(removed("Ключ удалён")));
        }
    });
    let weak = app.as_weak();
    l.on_choose_model(move |i| {
        use slint::Model;
        let Some(app) = weak.upgrade() else { return };
        let l = app.global::<Live>();
        if let Some(name) = l.get_models().row_data(i as usize)
            && update(&|c| c.options.local_model = name.to_string())
        {
            l.set_model_name(name);
            l.set_model_index(i);
        }
    });
}

fn read_options(app: &AppWindow, c: &mut AppConfig) {
    let l = app.global::<Live>();
    let theme = app.global::<Theme>();
    let night = c.active_profile == "Ночной";
    let o: &mut Options = &mut c.options;
    if !night {
        o.theme = theme.get_preset();
        o.accent = theme.get_tint();
    }
    o.mode = theme.get_mode();
    o.glow = theme.get_glow().round() as i32;
    o.radius = theme.get_radius().round() as i32;
    o.opacity = theme.get_opacity().round() as i32;
    o.user_name = l.get_user_name().trim().chars().take(40).collect();
    o.start = l.get_startup();
    o.tray = l.get_keep_in_tray();
    o.context = l.get_attach();
    o.processes = l.get_include_processes();
}
