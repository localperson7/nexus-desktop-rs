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
    let exe_path = std::env::current_exe()
        .ok()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "nexus-desktop-rs".to_string());
    l.set_hotkey_bind(automations::hyprland_bind_line(&exe_path).into());

    let weak_dir = app.as_weak();
    rt.spawn(async move {
        let dir = converter::default_media_dir().await;
        let has_ytdlp = Linux.run("yt-dlp", &["--version"]).await.is_ok();
        let has_ffmpeg = Linux.run("ffmpeg", &["-version"]).await.is_ok();
        let status = match (has_ytdlp, has_ffmpeg) {
            (true, true) => "yt-dlp · FFmpeg готовы".to_string(),
            (true, false) => "yt-dlp готов · установите ffmpeg".to_string(),
            (false, true) => "FFmpeg готов · установите yt-dlp".to_string(),
            (false, false) => "Установите yt-dlp и ffmpeg".to_string(),
        };
        let _ = weak_dir.upgrade_in_event_loop(move |a| {
            let g = a.global::<Live>();
            g.set_media_dir(dir.into());
            g.set_tools_status(status.into());
        });
    });

    let weak_hk = app.as_weak();
    let rt_hk = rt.clone();
    let exe_for_bind = exe_path.clone();
    l.on_bind_hotkey(move |live_register| {
        let w = weak_hk.clone();
        let exe = exe_for_bind.clone();
        rt_hk.spawn(async move {
            let msg = if live_register {
                automations::register_hyprland_bind(&exe)
                    .await
                    .unwrap_or_else(|e| e)
            } else {
                let line = automations::hyprland_bind_line(&exe);
                match automations::copy_text(&line, false).await {
                    Ok(()) => "Строка bind скопирована в буфер".to_string(),
                    Err(e) => e,
                }
            };
            let _ = w.upgrade_in_event_loop(move |a| {
                a.global::<Live>().set_hotkey_status(msg.into());
            });
        });
    });

    let weak_probe = app.as_weak();
    let rt_probe = rt.clone();
    l.on_probe_media(move |url| {
        let Some(app) = weak_probe.upgrade() else {
            return;
        };
        let l = app.global::<Live>();
        if l.get_media_probing() {
            return;
        }
        l.set_media_probing(true);
        l.set_media_preview_title("Проверка ссылки…".into());
        l.set_media_preview_meta("Запрос метаданных через yt-dlp".into());
        let w = weak_probe.clone();
        let url_str = url.to_string();
        rt_probe.spawn(async move {
            let res = crate::media::probe_url(&url_str).await;
            let _ = w.upgrade_in_event_loop(move |a| {
                let l = a.global::<Live>();
                l.set_media_probing(false);
                match res {
                    Ok(info) => {
                        l.set_media_preview_title(info.title.into());
                        l.set_media_preview_meta(info.meta.into());
                    }
                    Err(err) => {
                        l.set_media_preview_title("Не удалось проверить ссылку".into());
                        l.set_media_preview_meta(err.into());
                    }
                }
            });
        });
    });

    let weak_mdir = app.as_weak();
    let rt_mdir = rt.clone();
    l.on_pick_media_dir(move || {
        let w = weak_mdir.clone();
        rt_mdir.spawn(async move {
            let res = converter::dir_picker().await;
            let _ = w.upgrade_in_event_loop(move |a| match res {
                Ok(dir) => a.global::<Live>().set_media_dir(dir.into()),
                Err(e) => a.global::<Live>().set_job(e.into()),
            });
        });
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
        l.set_media_speed("—".into());
        l.set_media_eta("—".into());
        l.set_job("Обработка…".into());
        let custom_dir = download.then(|| l.get_media_dir().to_string());
        let w = weak.clone();
        let input = input.to_string();
        runtime.spawn(async move {
            let result = converter::run(
                download,
                input,
                f as usize,
                q as usize,
                custom_dir,
                |n, spd, eta| {
                    let _ = w.upgrade_in_event_loop(move |a| {
                        let l = a.global::<Live>();
                        l.set_fraction(n);
                        if let Some(s) = spd {
                            l.set_media_speed(s.into());
                        }
                        if let Some(e) = eta {
                            l.set_media_eta(e.into());
                        }
                    });
                },
            )
            .await;
            let _ = w.upgrade_in_event_loop(move |a| {
                let l = a.global::<Live>();
                l.set_working(false);
                l.set_media_speed("—".into());
                l.set_media_eta("—".into());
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
    l.set_otp_dbus(initial.otp_dbus);
    l.set_gmail_enabled(initial.gmail_enabled);
    l.set_gmail_email(initial.gmail_email.clone().into());
    l.set_gmail_ready(!initial.gmail_email.is_empty() && !initial.gmail_app_password.is_empty());
    l.set_caffeine(initial.caffeine);

    let (tx, rx) = tokio::sync::watch::channel((initial.clone(), app.get_active_profile().to_string()));
    let (clean_tx, clean_rx) = tokio::sync::watch::channel(initial.clean);
    let (otp_tx, otp_rx) = tokio::sync::watch::channel(initial.otp_dbus);
    let (caffeine_tx, caffeine_rx) = tokio::sync::watch::channel(initial.caffeine);
    let (gmail_tx, gmail_rx) = tokio::sync::watch::channel((
        initial.gmail_enabled,
        initial.gmail_email.clone(),
        initial.gmail_app_password.clone(),
    ));

    let profiles_tx = tx.clone();
    let cfg_auto = config.clone();
    let clean_tx_auto = clean_tx.clone();
    let otp_tx_auto = otp_tx.clone();
    let caffeine_tx_auto = caffeine_tx.clone();
    let gmail_tx_auto = gmail_tx.clone();
    let weak = app.as_weak();
    l.on_automate(move || {
        let Some(app) = weak.upgrade() else { return };
        let l = app.global::<Live>();
        let prev_rules = cfg_auto.lock().unwrap().options.automation.clone();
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
            otp_dbus: l.get_otp_dbus(),
            gmail_enabled: l.get_gmail_enabled(),
            gmail_email: prev_rules.gmail_email,
            gmail_app_password: prev_rules.gmail_app_password,
            caffeine: l.get_caffeine(),
        };
        if r.layout && automations::parse(&r.rules).is_none() {
            l.set_auto_state("Исправьте правила раскладки · не сохранено".into());
            return;
        }
        let mut c = cfg_auto.lock().unwrap();
        let mut next = c.clone();
        next.options.automation = r.clone();
        match next.save() {
            Ok(()) => {
                *c = next;
                tx.send_modify(|state| state.0 = r.clone());
                let _ = clean_tx_auto.send(r.clean);
                let _ = otp_tx_auto.send(r.otp_dbus);
                let _ = caffeine_tx_auto.send(r.caffeine);
                let _ = gmail_tx_auto.send((
                    r.gmail_enabled,
                    r.gmail_email,
                    r.gmail_app_password,
                ));
                l.set_auto_state("Настройки автоматизаций сохранены".into());
            }
            Err(e) => l.set_auto_state(e.to_string().into()),
        }
    });

    // Save / forget opt-in Gmail IMAP credentials (persisted in XDG_CONFIG_HOME with 0600 perms)
    let weak_gs = app.as_weak();
    let cfg_gs = config.clone();
    let gmail_tx_save = gmail_tx.clone();
    l.on_save_gmail(move |email, pass| {
        let Some(app) = weak_gs.upgrade() else { return };
        let l = app.global::<Live>();
        let email = email.trim().to_string();
        let pass = pass.trim().to_string();
        if email.is_empty() || pass.is_empty() {
            l.set_auto_state("Введите адрес Gmail и App Password".into());
            return;
        }
        let mut c = cfg_gs.lock().unwrap();
        let mut next = c.clone();
        next.options.automation.gmail_email = email.clone();
        next.options.automation.gmail_app_password = pass.clone();
        next.options.automation.gmail_enabled = true;
        match next.save() {
            Ok(()) => {
                *c = next;
                l.set_gmail_email(email.clone().into());
                l.set_gmail_ready(true);
                l.set_gmail_enabled(true);
                let _ = gmail_tx_save.send((true, email, pass));
                l.set_auto_state("Gmail IMAP сохранён (проверка каждые 15 с)".into());
            }
            Err(e) => l.set_auto_state(e.to_string().into()),
        }
    });

    let weak_gf = app.as_weak();
    let cfg_gf = config.clone();
    let gmail_tx_forget = gmail_tx.clone();
    l.on_forget_gmail(move || {
        let Some(app) = weak_gf.upgrade() else { return };
        let l = app.global::<Live>();
        let mut c = cfg_gf.lock().unwrap();
        let mut next = c.clone();
        next.options.automation.gmail_enabled = false;
        next.options.automation.gmail_email.clear();
        next.options.automation.gmail_app_password.clear();
        if next.save().is_ok() {
            *c = next;
        }
        l.set_gmail_enabled(false);
        l.set_gmail_email("".into());
        l.set_gmail_ready(false);
        let _ = gmail_tx_forget.send((false, String::new(), String::new()));
        l.set_auto_state("Данные Gmail удалены".into());
    });

    let weak_gc = app.as_weak();
    let cfg_gc = config.clone();
    let rt_gc = rt.clone();
    l.on_check_gmail_now(move || {
        let (email, pass) = {
            let c = cfg_gc.lock().unwrap();
            (
                c.options.automation.gmail_email.clone(),
                c.options.automation.gmail_app_password.clone(),
            )
        };
        let w = weak_gc.clone();
        rt_gc.spawn(async move {
            match automations::otp::check_gmail_imap_once(&email, &pass).await {
                Ok(Some((_, code))) => {
                    let _ = automations::copy_text(&code, false).await;
                    publish_otp_code(w, code, "Gmail IMAP".into());
                }
                Ok(None) => {
                    let _ = w.upgrade_in_event_loop(|a| {
                        a.global::<Live>()
                            .set_auto_state("В новых письмах Gmail коды 2FA не найдены".into());
                    });
                }
                Err(e) => {
                    let _ = w.upgrade_in_event_loop(move |a| {
                        a.global::<Live>().set_auto_state(e.into());
                    });
                }
            }
        });
    });

    // CLI hotkeys binder (0=EN↔RU, 1=OCR, 2=Color Picker)
    let weak_bh = app.as_weak();
    let rt_bh = rt.clone();
    let exe_bh = exe_path.clone();
    l.on_bind_cli_hotkey(move |kind| {
        let w = weak_bh.clone();
        let exe = exe_bh.clone();
        rt_bh.spawn(async move {
            let msg = automations::register_hyprland_hotkey(&exe, kind)
                .await
                .unwrap_or_else(|e| e);
            let _ = w.upgrade_in_event_loop(move |a| {
                a.global::<Live>().set_hotkey_status(msg.into());
            });
        });
    });

    // 1-click OCR Screen Region
    let weak_ocr = app.as_weak();
    let rt_ocr = rt.clone();
    l.on_run_ocr(move || {
        let w = weak_ocr.clone();
        rt_ocr.spawn(async move {
            let msg = automations::ocr_region_cli().await.unwrap_or_else(|e| e);
            let _ = w.upgrade_in_event_loop(move |a| {
                a.global::<Live>().set_action_state(msg.into());
            });
        });
    });

    // 1-click Color Picker (hyprpicker -a)
    let weak_cp = app.as_weak();
    let rt_cp = rt.clone();
    l.on_run_color_picker(move || {
        let w = weak_cp.clone();
        rt_cp.spawn(async move {
            match automations::pick_color_hex().await {
                Ok(hex) => {
                    let rgb = parse_hex_rgb(&hex);
                    let _ = w.upgrade_in_event_loop(move |a| {
                        let g = a.global::<Live>();
                        g.set_picked_hex(hex.clone().into());
                        if let Some((r, gr, b)) = rgb {
                            g.set_picked_color(slint::Color::from_rgb_u8(r, gr, b));
                        }
                        g.set_has_picked_color(true);
                        g.set_action_state(format!("Цвет {hex} скопирован в буфер").into());
                    });
                }
                Err(e) => {
                    let _ = w.upgrade_in_event_loop(move |a| {
                        a.global::<Live>().set_action_state(e.into());
                    });
                }
            }
        });
    });

    // 1-click Strip Clipboard Formatting (plain-text paste)
    let weak_sf = app.as_weak();
    let rt_sf = rt.clone();
    l.on_strip_formatting(move || {
        let w = weak_sf.clone();
        rt_sf.spawn(async move {
            let msg = automations::strip_clipboard_formatting()
                .await
                .unwrap_or_else(|e| e);
            let _ = w.upgrade_in_event_loop(move |a| {
                a.global::<Live>().set_action_state(msg.into());
            });
        });
    });

    // OTP copy & manual clear
    let weak_oc = app.as_weak();
    let rt_oc = rt.clone();
    l.on_copy_otp(move || {
        let Some(app) = weak_oc.upgrade() else { return };
        let code = app.global::<Live>().get_otp_code().to_string();
        if code.is_empty() {
            return;
        }
        let w = weak_oc.clone();
        rt_oc.spawn(async move {
            let msg = match automations::copy_text(&code, false).await {
                Ok(()) => format!("Код {code} скопирован в буфер"),
                Err(e) => e,
            };
            let _ = w.upgrade_in_event_loop(move |a| {
                a.global::<Live>().set_action_state(msg.into());
            });
        });
    });

    let weak_ocl = app.as_weak();
    l.on_clear_otp(move || {
        if let Some(app) = weak_ocl.upgrade() {
            let g = app.global::<Live>();
            g.set_otp_code("".into());
            g.set_otp_source("".into());
        }
    });

    // Spawn event-driven background watchers (zero live calls in unit tests since tools::wire isn't invoked in tests)
    {
        let w = app.as_weak();
        let w_stat = app.as_weak();
        rt.spawn(automations::watchers::watch_hyprland_socket2(
            rx.clone(),
            move |prof| {
                let _ = w.upgrade_in_event_loop(move |a| {
                    if a.get_active_profile() != prof {
                        a.invoke_select_profile(prof.into());
                    }
                });
            },
            move |err| {
                let _ = w_stat.upgrade_in_event_loop(move |a| {
                    a.global::<Live>().set_auto_state(err.into());
                });
            },
        ));
    }
    {
        let w = app.as_weak();
        rt.spawn(automations::watchers::watch_clipboard_clean_urls(
            clean_rx,
            move |msg| {
                let _ = w.upgrade_in_event_loop(move |a| {
                    a.global::<Live>().set_clip_status(msg.into());
                });
            },
        ));
    }
    {
        let w = app.as_weak();
        rt.spawn(automations::otp::watch_dbus_notifications(
            otp_rx,
            move |code, src| {
                publish_otp_code(w.clone(), code, src);
            },
        ));
    }
    {
        let w = app.as_weak();
        rt.spawn(automations::watchers::watch_caffeine(
            caffeine_rx,
            move |msg| {
                let _ = w.upgrade_in_event_loop(move |a| {
                    a.global::<Live>().set_action_state(msg.into());
                });
            },
        ));
    }
    {
        let w = app.as_weak();
        rt.spawn(watch_gmail_imap(w, gmail_rx));
    }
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
fn parse_hex_rgb(hex: &str) -> Option<(u8, u8, u8)> {
    let h = hex.strip_prefix('#')?;
    if h.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&h[0..2], 16).ok()?;
    let g = u8::from_str_radix(&h[2..4], 16).ok()?;
    let b = u8::from_str_radix(&h[4..6], 16).ok()?;
    Some((r, g, b))
}

fn publish_otp_code(w: slint::Weak<AppWindow>, code: String, source: String) {
    let code_for_clear = code.clone();
    let w_clear = w.clone();
    let _ = w.upgrade_in_event_loop(move |a| {
        let g = a.global::<Live>();
        g.set_otp_code(code.clone().into());
        g.set_otp_source(source.clone().into());
        g.set_action_state(format!("Код 2FA {code} скопирован ({source})").into());
    });
    // Security auto-clear after 60 seconds (only clears if no newer code arrived)
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(60)).await;
        let _ = w_clear.upgrade_in_event_loop(move |a| {
            let g = a.global::<Live>();
            if g.get_otp_code() == code_for_clear.as_str() {
                g.set_otp_code("".into());
                g.set_otp_source("".into());
            }
        });
    });
}

async fn watch_gmail_imap(
    w: slint::Weak<AppWindow>,
    mut rx: tokio::sync::watch::Receiver<(bool, String, String)>,
) {
    let mut last_uid = String::new();
    loop {
        let (enabled, email, pass) = rx.borrow_and_update().clone();
        if !enabled || email.is_empty() || pass.is_empty() {
            if rx.changed().await.is_err() {
                break;
            }
            continue;
        }
        if let Ok(Some((uid, code))) = automations::otp::check_gmail_imap_once(&email, &pass).await
            && uid != last_uid
        {
            last_uid = uid;
            let _ = automations::copy_text(&code, false).await;
            publish_otp_code(w.clone(), code, "Gmail IMAP".into());
        }
        tokio::select! {
            res = rx.changed() => if res.is_err() { break; },
            _ = tokio::time::sleep(Duration::from_secs(15)) => {}
        }
    }
}

async fn watch(w: slint::Weak<AppWindow>, mut rx: tokio::sync::watch::Receiver<(Rules, String)>) {
    let mut was_night = false;
    let mut previous = rx.borrow().0.clone();
    loop {
        tokio::select! {
            v = rx.changed() => {
                if v.is_err() { break; }
                let next = rx.borrow().0.clone();
                if next.night != previous.night { was_night = false; }
                previous = next;
            },
            _ = tokio::time::sleep(Duration::from_secs(10)) => {}
        }
        let (r, _) = rx.borrow_and_update().clone();
        if !(r.night || r.gpu) {
            continue;
        }
        let mut profile = None;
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
