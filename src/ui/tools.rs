use super::*;
use crate::{
    actions::{Linux, Runner},
    automations::{self, Rules},
    converter,
};
use slint::Model;
use tokio::runtime::Handle;
pub(super) type Shutdown = (
    tokio::sync::oneshot::Sender<()>,
    tokio::task::JoinHandle<()>,
);
pub(super) fn wire(app: &AppWindow, rt: &Handle, config: Arc<Mutex<AppConfig>>) -> Shutdown {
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
    l.set_clean(initial.clean);
    l.set_work_clean(initial.work_clean);
    l.set_performance(initial.performance);
    l.set_stream_mic(initial.stream_mic);
    l.set_layout(initial.layout);
    l.set_rules(initial.rules.clone().into());
    l.set_game(initial.game);
    l.set_night(initial.night);
    l.set_gpu(initial.gpu);
    let (tx, rx) = tokio::sync::watch::channel((initial, app.get_active_profile().to_string()));
    let profiles_tx = tx.clone();
    let weak = app.as_weak();
    l.on_automate(move || {
        let Some(app) = weak.upgrade() else { return };
        let l = app.global::<Live>();
        let r = Rules {
            work_clean: l.get_work_clean(),
            clean: l.get_clean(),
            performance: l.get_performance(),
            stream_mic: l.get_stream_mic(),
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
                tx.send_modify(|state| state.0 = r);
                l.set_auto_state("Сохранено".into())
            }
            Err(e) => l.set_auto_state(e.to_string().into()),
        }
    });
    let w = app.as_weak();
    let handle = rt.clone();
    l.on_clip(move |url| {
        let w = w.clone();
        handle.spawn(async move {
            let result = clip(url).await.unwrap_or_else(|e| e);
            let _ =
                w.upgrade_in_event_loop(move |a| a.global::<Live>().set_clip_status(result.into()));
        });
    });
    let window = app.as_weak();
    l.on_run_profile(move |gaming| {
        if let Some(app) = window.upgrade() {
            app.invoke_select_profile(
                if gaming {
                    "Игровой"
                } else {
                    "Ночной"
                }
                .into(),
            );
        }
    });
    let (send, mut recv) = tokio::sync::watch::channel(None::<(String, bool, bool)>);
    let weak = app.as_weak();
    l.on_apply_profile(move |name| {
        let Some(a) = weak.upgrade() else { return };
        let l = a.global::<Live>();
        l.set_effect("Применение…".into());
        profiles_tx.send_modify(|state| state.1 = name.to_string());
        send.send_replace(Some((
            name.to_string(),
            l.get_performance(),
            l.get_stream_mic(),
        )));
    });
    let weak = app.as_weak();
    let (stop, mut stopping) = tokio::sync::oneshot::channel();
    let worker=rt.spawn(async move{
        let mut saved=None;
        loop{tokio::select!{biased; _=&mut stopping=>break, result=recv.changed()=>if result.is_err(){break}}
            let Some((name,perf,mic))=recv.borrow_and_update().clone()else{continue};
            let mut info=crate::profiles::dispatch(&Linux,&name,mic).await;
            let blur=crate::profiles::blur(&Linux,perf&&name=="Игровой",&mut saved).await.unwrap_or_else(|e|e);
            if !blur.is_empty(){info+=&format!(" · {blur}")}
            let _=weak.upgrade_in_event_loop(move|a|if a.get_active_profile()==name.as_str(){a.global::<Live>().set_effect(info.into())});
        }
        if let Err(e)=crate::profiles::blur(&Linux,false,&mut saved).await{eprintln!("Hyprland: {e}");}
    });
    rt.spawn(watch(app.as_weak(), rx));
    (stop, worker)
}
async fn clip(url: bool) -> Result<String, String> {
    tokio::time::timeout(Duration::from_secs(3), automations::clipboard(url))
        .await
        .map_err(|_| "Буфер недоступен")??;
    Ok(if url {
        "Ссылка очищена"
    } else {
        "Раскладка исправлена"
    }
    .into())
}
async fn watch(w: slint::Weak<AppWindow>, mut rx: tokio::sync::watch::Receiver<(Rules, String)>) {
    let mut last = String::new();
    let mut was_night = false;
    let mut previous = rx.borrow().0.clone();
    loop {
        tokio::select! {
            v = rx.changed() => {
                if v.is_err() { break; }
                let next = rx.borrow().0.clone();
                if next.game != previous.game || next.rules != previous.rules || next.layout != previous.layout {
                    last.clear();
                }
                if next.night != previous.night { was_night = false; }
                previous = next;
            },
            _ = tokio::time::sleep(Duration::from_secs(3)) => {}
        }
        let (r, profile_name) = rx.borrow_and_update().clone();
        if r.clean || (r.work_clean && matches!(profile_name.as_str(), "Рабочий" | "Фокус / Код"))
        {
            let result = clip(true).await;
            if let Some(msg) = match result {
                Ok(v) => Some(v),
                Err(e) if e.contains("wl-") => Some(e),
                _ => None,
            } {
                let _ = w
                    .upgrade_in_event_loop(move |a| a.global::<Live>().set_clip_status(msg.into()));
            }
        }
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
