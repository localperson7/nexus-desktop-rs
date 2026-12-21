use super::*;
use crate::{config::Options, intelligence::byok};
use slint::Model;
fn apply(app: &AppWindow, o: &Options) {
    let l = app.global::<Live>();
    let theme = app.global::<Theme>();
    let night = app.get_active_profile() == "Ночной";
    theme.set_preset(if night { 3 } else { o.theme.clamp(0, 3) });
    theme.set_tint(if night { 5 } else { o.accent.clamp(0, 5) });
    l.set_startup(o.start.clamp(0, 7));
    l.set_attach(o.context);
    l.set_include_processes(o.processes);
    l.set_cloud(o.cloud);
    l.set_cloud_ready(!o.key.is_empty() && !o.model.is_empty());
    l.set_endpoint(o.endpoint.clone().into());
    l.set_remote_model(o.model.clone().into());
    l.set_preferred(o.local_model.clone().into());
    select(app);
    super::refresh_plot_theme(app);
}
fn select(app: &AppWindow) {
    let l = app.global::<Live>();
    let list = l.get_models();
    let index = list
        .iter()
        .skip(1)
        .position(|v| v == l.get_preferred())
        .map_or(0, |n| n + 1);
    l.set_model_index(index as i32);
    l.set_model_name(list.row_data(index.max(1)).unwrap_or_default());
}
pub(super) fn models(app: &AppWindow, status: &OllamaStatus) {
    let mut names = vec![slint::SharedString::from("Автовыбор")];
    if let Some(best) = status.selected() {
        names.push(best.into());
        for name in &status.models {
            if name != best && crate::intelligence::local(name) {
                names.push(name.as_str().into())
            }
        }
    }
    app.global::<Live>()
        .set_models(Rc::new(VecModel::from(names)).into());
    select(app);
}
enum Update {
    Settings,
    Credentials(String, String, String),
    Forget,
}
pub(super) fn wire(
    app: &AppWindow,
    cfg: Arc<Mutex<AppConfig>>,
    persist: impl Fn(&AppConfig) -> std::io::Result<()> + Clone + 'static,
) {
    apply(app, &cfg.lock().unwrap().options);
    let live = app.global::<Live>();
    live.set_setup(live.get_cloud() && !live.get_cloud_ready());
    let weak = app.as_weak();
    let save = move |change: Update| {
        let Some(app) = weak.upgrade() else { return };
        let l = app.global::<Live>();
        let theme = app.global::<Theme>();
        let mut config = cfg.lock().unwrap();
        let mut next = config.clone();
        let o = &mut next.options;
        if app.get_active_profile() != "Ночной" {
            o.theme = theme.get_preset();
            o.accent = theme.get_tint();
        }
        o.start = l.get_startup();
        o.context = l.get_attach();
        o.processes = l.get_include_processes();
        o.local_model = l.get_preferred().into();
        o.cloud = l.get_cloud();
        let reset = o.cloud != config.options.cloud || !matches!(change, Update::Settings);
        if reset && l.get_busy() {
            apply(&app, &config.options);
            l.set_feedback("Дождитесь ответа".into());
            return;
        }
        match change {
            Update::Credentials(url, key, model) => {
                if let Err(e) = byok::endpoint(&url) {
                    l.set_feedback(e.into());
                    return;
                }
                if key.trim().is_empty() || model.trim().is_empty() {
                    l.set_feedback("Введите модель и ключ".into());
                    return;
                }
                o.endpoint = url.trim().into();
                o.key = key.trim().into();
                o.model = model.trim().into();
            }
            Update::Forget => {
                o.key.clear();
                o.cloud = false;
            }
            Update::Settings => {}
        }
        if let Err(e) = persist(&next) {
            apply(&app, &config.options);
            l.set_feedback(format!("Не сохранено: {e}").into());
            return;
        }
        *config = next;
        apply(&app, &config.options);
        if reset {
            l.set_messages(ModelRc::default());
            l.set_chat_state("".into());
            l.set_setup(l.get_cloud() && !l.get_cloud_ready());
        }
        l.set_feedback("Сохранено".into());
    };
    let l = app.global::<Live>();
    let normal = save.clone();
    l.on_save(move || normal(Update::Settings));
    let forget = save.clone();
    l.on_forget(move || forget(Update::Forget));
    l.on_credentials(move |url, key, model| {
        save(Update::Credentials(url.into(), key.into(), model.into()))
    });
}
