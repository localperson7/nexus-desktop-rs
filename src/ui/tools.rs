use super::*;
use crate::{
    actions::{Linux, Runner},
    automations::{self, Rules},
    converter,
};
use slint::Model;
use tokio::runtime::Handle;
pub(super) fn wire(app: &AppWindow, rt: &Handle, config: Arc<Mutex<AppConfig>>) {
    let l = app.global::<Live>();
    l.on_extract(|s| {
        automations::single_code(s.as_str())
            .unwrap_or_default()
            .into()
    });
    let preview = app.as_weak();
    l.on_preview(move |source, format| {
        if let Some(app) = preview.upgrade() {
            let dst = converter::output(std::path::Path::new(source.as_str()), format as usize)
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            app.global::<Live>().set_destination(dst.into());
        }
    });
    let weak = app.as_weak();
    let runtime = rt.clone();
    l.on_start(move |download, input, f, q| {
        let Some(app) = weak.upgrade() else { return };
        let l = app.global::<Live>();
        if l.get_working() {
            return;
        }
        l.set_working(true);
        l.set_fraction(0.);
        l.set_job("Обработка…".into());
        let w = weak.clone();
        let input = input.to_string();
        runtime.spawn(async move {
            let result = converter::run(download, input, f as usize, q as usize, |n| {
                let _ = w.upgrade_in_event_loop(move |a| a.global::<Live>().set_fraction(n));
            })
            .await;
            let _ = w.upgrade_in_event_loop(move |a| {
                let l = a.global::<Live>();
                l.set_working(false);
                match result {
                    Ok(path) => {
                        l.set_fraction(1.);
                        l.set_job("Готово".into());
                        let old = if download {
                            l.get_downloads()
                        } else {
                            l.get_conversions()
                        };
                        let rows = std::iter::once(path.into())
                            .chain(old.iter())
                            .take(8)
                            .collect::<Vec<_>>();
                        let model = Rc::new(VecModel::from(rows)).into();
                        if download {
                            l.set_downloads(model)
                        } else {
                            l.set_conversions(model)
                        }
                    }
                    Err(e) => l.set_job(e.into()),
                }
            });
        });
    });
    let weak = app.as_weak();
    let runtime = rt.clone();
    l.on_pick(move || {
        let w = weak.clone();
        runtime.spawn(async move {
            let res = converter::picker().await;
            let _ = w.upgrade_in_event_loop(move |a| match res {
                Ok(s) => a.global::<Live>().set_source(s.into()),
                Err(e) => a.global::<Live>().set_job(e.into()),
            });
        });
    });
    let weak = app.as_weak();
    let runtime = rt.clone();
    l.on_folder(move |p| {
        let w = weak.clone();
        let path = p.to_string();
        runtime.spawn(async move {
            if let Some(dir) = std::path::Path::new(&path)
                .parent()
                .and_then(|d| d.to_str())
                && let Err(e) = Linux.run("xdg-open", &[dir]).await
            {
                let _ = w.upgrade_in_event_loop(move |a| a.global::<Live>().set_job(e.into()));
            }
        });
    });
    let initial = config.lock().unwrap().options.automation.clone();
    l.set_layout(initial.layout);
    l.set_rules(initial.rules.clone().into());
    l.set_game(initial.game);
    l.set_night(initial.night);
    l.set_gpu(initial.gpu);
    let (tx, rx) = tokio::sync::watch::channel(initial);
    let weak = app.as_weak();
    l.on_automate(move || {
        let Some(app) = weak.upgrade() else { return };
        let l = app.global::<Live>();
        let r = Rules {
            layout: l.get_layout(),
            rules: l.get_rules().into(),
            game: l.get_game(),
            night: l.get_night(),
            gpu: l.get_gpu(),
        };
        if r.layout && automations::parse(&r.rules).is_none() {
            l.set_auto_state("Исправьте правила · не сохранено".into());
            return;
        }
        let mut c = config.lock().unwrap();
        let mut next = c.clone();
        next.options.automation = r.clone();
        match next.save() {
            Ok(()) => {
                *c = next;
                tx.send_replace(r);
                l.set_auto_state("Сохранено".into())
            }
            Err(e) => l.set_auto_state(e.to_string().into()),
        }
    });
    rt.spawn(watch(app.as_weak(), rx));
}
async fn watch(w: slint::Weak<AppWindow>, mut rx: tokio::sync::watch::Receiver<Rules>) {
    let mut last = String::new();
    let mut was_night = false;
    loop {
        tokio::select! {v=rx.changed()=>{if v.is_err(){break}last.clear();was_night=false;},_=tokio::time::sleep(Duration::from_secs(3))=>{}}
        let r = rx.borrow_and_update().clone();
        if !(r.layout || r.game || r.night || r.gpu) {
            continue;
        }
        let mut error = None;
        let mut profile = None;
        if r.layout || r.game {
            match automations::active().await {
                Ok(class) if class != last => {
                    last = class.clone();
                    if r.game && class.starts_with("steam_app_") {
                        profile = Some("Игровой")
                    }
                    if r.layout
                        && let Some((_, idx)) = automations::parse(&r.rules)
                            .unwrap_or_default()
                            .into_iter()
                            .find(|p| p.0 == class)
                    {
                        error = Linux
                            .run("hyprctl", &["switchxkblayout", "all", &idx.to_string()])
                            .await
                            .err()
                    }
                }
                Err(e) => error = Some(e),
                _ => {}
            }
        }
        if r.night
            && let Ok(hour) = Linux.run("date", &["+%H"]).await
        {
            let night = hour.as_str() >= "23" || hour.as_str() < "07";
            if night && !was_night {
                profile = Some("Ночной")
            }
            was_night = night;
        }
        if w.upgrade_in_event_loop(move |a| {
            if let Some(p) = profile
                && a.get_active_profile() != p
            {
                a.invoke_select_profile(p.into())
            }
            let l = a.global::<Live>();
            if let Some(e) = error {
                l.set_auto_state(e.into())
            }
            l.set_alert(
                r.gpu && !l.get_quiet() && a.get_monitoring_active() && a.get_gpu_usage() >= 95.,
            );
        })
        .is_err()
        {
            break;
        }
    }
}
