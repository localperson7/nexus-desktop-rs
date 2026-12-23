//! Automations, converter and downloader wiring.
use super::*;
use crate::{
    actions::{Linux, Runner},
    automations::{self, Rules},
    converter,
    hypr::Hotkey,
};
use slint::Model;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::{runtime::Handle, sync::watch, task::JoinHandle};

/// Background work that has to undo system changes before the process exits.
pub(super) struct Shutdown {
    profile_stop: tokio::sync::oneshot::Sender<()>,
    profile: JoinHandle<()>,
    awake_stop: tokio::sync::oneshot::Sender<()>,
    awake_task: JoinHandle<()>,
    hotkeys_stop: tokio::sync::oneshot::Sender<()>,
    hotkeys: JoinHandle<()>,
    jobs: Jobs,
    code: CopiedCode,
}

/// The sign-in code NEXUS last put into the clipboard.
type CopiedCode = Arc<Mutex<Option<String>>>;

/// The running conversion or download; the lock is held until it has cleaned up.
#[derive(Clone, Default)]
struct Jobs {
    cancel: Arc<Notify>,
    running: Arc<tokio::sync::Mutex<()>>,
}

impl Shutdown {
    pub(super) async fn finish(self) {
        let _ = self.profile_stop.send(());
        let _ = self.hotkeys_stop.send(());
        let _ = self.awake_stop.send(());
        self.jobs.cancel.notify_waiters();
        let code = self.code.lock().unwrap().take();
        if let Some(code) = code {
            automations::forget_copied(&code).await;
        }
        let limit = Duration::from_secs(6);
        let (profile, awake, hotkeys, _) = tokio::join!(
            tokio::time::timeout(limit, self.profile),
            tokio::time::timeout(limit, self.awake_task),
            tokio::time::timeout(limit, self.hotkeys),
            tokio::time::timeout(limit, self.jobs.running.lock())
        );
        if !matches!(
            (profile, awake, hotkeys),
            (Ok(Ok(())), Ok(Ok(())), Ok(Ok(())))
        ) {
            eprintln!(
                "{}",
                crate::tr!("Не удалось подтвердить возврат системных настроек")
            );
        }
    }
}

/// Runs an async action and shows its outcome as a toast.
fn report(
    rt: &Handle,
    app: &slint::Weak<AppWindow>,
    work: impl Future<Output = Result<String, String>> + Send + 'static,
) {
    let app = app.clone();
    rt.spawn(async move {
        let result = work.await;
        let _ = app.upgrade_in_event_loop(move |a| toast(&a, result));
    });
}

pub(super) fn wire(app: &AppWindow, rt: &Handle, config: Arc<Mutex<AppConfig>>) -> Shutdown {
    let jobs = converter_tools(app, rt, config.clone());
    let code = CopiedCode::default();
    one_click_tools(app, rt);

    let l = app.global::<Live>();
    let initial = config.lock().unwrap().options.automation.clone();
    show_rules(&l, &initial);

    let (rules_tx, rules_rx) = watch::channel((
        initial.clone(),
        app.global::<Live>().get_active_profile().to_string(),
    ));
    let (clean_tx, clean_rx) = watch::channel(initial.clean);
    let (otp_tx, otp_rx) = watch::channel(initial.otp_dbus);
    let (awake_tx, awake_rx) = watch::channel(initial.caffeine);
    let (gmail_tx, gmail_rx) = watch::channel(gmail_state(&initial));

    let recheck = gmail_tx.clone();

    // Single place that persists rules and hands them to the watchers.
    let apply = {
        let weak = app.as_weak();
        let rules_tx = rules_tx.clone();
        let awake_tx = awake_tx.clone();
        move |edit: &dyn Fn(&mut Rules)| -> bool {
            let Some(app) = weak.upgrade() else {
                return false;
            };
            let mut cfg = config.lock().unwrap();
            let mut next = cfg.clone();
            edit(&mut next.options.automation);
            let rules = next.options.automation.clone();
            let l = app.global::<Live>();
            let result = if rules.layout && automations::parse(&rules.rules).is_none() {
                Err(crate::lang::t("Правила записываются так: kitty=0,telegram=1").to_string())
            } else {
                next.save().map_err(|e| crate::tr!("Не сохранено: {}", e))
            };
            if let Err(e) = result {
                show_rules(&l, &cfg.options.automation);
                toast(&app, Err(e));
                return false;
            }
            *cfg = next;
            show_rules(&l, &rules);
            // Unrelated switches must not restart these: the mail check would lose its place.
            send_changed(&clean_tx, rules.clean);
            send_changed(&otp_tx, rules.otp_dbus);
            send_changed(&awake_tx, rules.caffeine);
            send_changed(&gmail_tx, gmail_state(&rules));
            rules_tx.send_modify(|s| s.0 = rules);
            true
        }
    };

    let weak = app.as_weak();
    let save = apply.clone();
    let seen = std::cell::Cell::new((initial.performance, initial.stream_mic));
    l.on_automate(move || {
        let Some(app) = weak.upgrade() else { return };
        let l = app.global::<Live>();
        let before = seen.get();
        let saved = save(&|r| {
            r.clean = l.get_clean();
            r.performance = l.get_performance();
            r.stream_mic = l.get_stream_mic();
            r.layout = l.get_layout();
            r.rules = l.get_rules().into();
            r.game = l.get_game();
            r.night = l.get_night();
            r.gpu = l.get_gpu();
            r.otp_dbus = l.get_otp_dbus();
            r.gmail_enabled = l.get_gmail_enabled() && l.get_gmail_ready();
            r.caffeine = l.get_caffeine();
            r.hotkey_layout = l.get_hotkey_layout();
            r.hotkey_word = l.get_hotkey_word();
            r.hotkey_ocr = l.get_hotkey_ocr();
            r.hotkey_picker = l.get_hotkey_picker();
            r.hotkey_clipboard = l.get_hotkey_clipboard();
        });
        // A failed save has put the switches back, so read them again.
        seen.set((l.get_performance(), l.get_stream_mic()));
        // These two act on the current profile at once; its volume is left alone.
        let active = l.get_active_profile();
        if saved
            && ((before.0 != l.get_performance() && active == GAMING)
                || (!before.1 && l.get_stream_mic() && active == STREAM))
        {
            l.invoke_apply_profile(active, -1);
        }
    });
    let weak = app.as_weak();
    let save = apply.clone();
    l.on_save_gmail(move |email, password| {
        let Some(app) = weak.upgrade() else { return };
        let (email, password) = (email.trim().to_string(), password.replace(' ', ""));
        if !email.contains('@') || password.is_empty() {
            toast(
                &app,
                Err(crate::lang::t("Введите адрес Gmail и пароль приложения").into()),
            );
            return;
        }
        if save(&|r| {
            r.gmail_email = email.clone();
            r.gmail_app_password = password.clone();
            r.gmail_enabled = true;
        }) {
            // Check at once even if nothing changed and the watcher is backing off.
            recheck.send_modify(|_| {});
            toast(
                &app,
                Ok(crate::lang::t("Сохранено, проверяю вход в почту…").into()),
            );
        }
    });
    let weak = app.as_weak();
    let save = apply.clone();
    l.on_forget_gmail(move || {
        if save(&|r| {
            r.gmail_enabled = false;
            r.gmail_email.clear();
            r.gmail_app_password.clear();
        }) && let Some(app) = weak.upgrade()
        {
            toast(&app, Ok(removed(crate::lang::t("Адрес и пароль удалены"))));
        }
    });

    let exe = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "nexus-desktop-rs".into());
    let weak = app.as_weak();
    let handle = rt.clone();
    let bind_exe = exe.clone();
    l.on_copy_bind(move |id| {
        let Some(key) = Hotkey::from_id(id) else {
            return;
        };
        let line = key.bind_line(&bind_exe);
        report(&handle, &weak, async move {
            automations::copy_text(&line, false).await?;
            Ok(crate::lang::t("Строка для конфигурации Hyprland скопирована").into())
        });
    });

    let (weak, handle) = (app.as_weak(), rt.clone());
    l.on_copy(move |line| {
        report(&handle, &weak, async move {
            automations::copy_text(&line, false).await?;
            Ok(crate::lang::t("Команда скопирована").into())
        });
    });

    let problem = |app: &AppWindow| {
        let weak = app.as_weak();
        move |text: String| {
            let _ = weak.upgrade_in_event_loop(move |a| toast(&a, Err(text)));
        }
    };
    let weak = app.as_weak();
    let hotkey_problem = move |failed: Option<Hotkey>, text: String| {
        let _ = weak.upgrade_in_event_loop(move |a| {
            // The switch shows what actually works.
            let l = a.global::<Live>();
            if let Some(key) = failed {
                match key {
                    Hotkey::Layout => l.set_hotkey_layout(false),
                    Hotkey::Word => l.set_hotkey_word(false),
                    Hotkey::Ocr => l.set_hotkey_ocr(false),
                    Hotkey::Picker => l.set_hotkey_picker(false),
                    Hotkey::Clipboard => l.set_hotkey_clipboard(false),
                }
                l.invoke_automate();
            }
            toast(&a, Err(text));
        });
    };
    let (hotkeys_stop, stopped) = tokio::sync::oneshot::channel();
    let hotkeys = rt.spawn(automations::watchers::watch_hotkeys(
        rules_rx.clone(),
        exe,
        hotkey_problem,
        stopped,
    ));
    let weak = app.as_weak();
    rt.spawn(automations::watchers::watch_hyprland_socket2(
        rules_rx.clone(),
        move |profile| {
            let _ = weak.upgrade_in_event_loop(move |a| switch_profile(&a, profile));
        },
        problem(app),
    ));
    let weak = app.as_weak();
    rt.spawn(automations::watchers::watch_clipboard_clean_urls(
        clean_rx,
        move |text| {
            let _ = weak.upgrade_in_event_loop(move |a| toast(&a, Ok(text)));
        },
    ));
    let weak = app.as_weak();
    let handle = rt.clone();
    let copied = code.clone();
    rt.spawn(automations::otp::watch_dbus_notifications(
        otp_rx,
        move |code, source| publish_code(&handle, weak.clone(), copied.clone(), code, source),
    ));
    rt.spawn(watch_mail(
        app.as_weak(),
        rt.clone(),
        code.clone(),
        gmail_rx,
    ));
    rt.spawn(watch_schedule(app.as_weak(), rules_rx));
    let weak = app.as_weak();
    let (awake_stop, awake_stopped) = tokio::sync::oneshot::channel();
    let awake_task = rt.spawn(automations::watchers::watch_caffeine(
        awake_rx,
        move |result| {
            let _ = weak.upgrade_in_event_loop(move |a| toast(&a, result));
        },
        awake_stopped,
    ));

    let (profile_stop, profile) = profile_effects(app, rt, rules_tx);
    // Blur was given back when NEXUS closed; the saved gaming profile takes it again.
    if initial.performance && l.get_active_profile() == GAMING {
        l.invoke_apply_profile(GAMING.into(), -1);
    }
    Shutdown {
        profile_stop,
        profile,
        awake_stop,
        awake_task,
        hotkeys_stop,
        hotkeys,
        jobs,
        code,
    }
}

fn send_changed<T: PartialEq>(tx: &watch::Sender<T>, value: T) {
    tx.send_if_modified(|old| {
        let changed = *old != value;
        *old = value;
        changed
    });
}

fn show_rules(l: &Live, r: &Rules) {
    l.set_clean(r.clean);
    l.set_performance(r.performance);
    l.set_stream_mic(r.stream_mic);
    l.set_layout(r.layout);
    l.set_rules(r.rules.clone().into());
    l.set_game(r.game);
    l.set_night(r.night);
    l.set_gpu(r.gpu);
    l.set_otp_dbus(r.otp_dbus);
    l.set_gmail_ready(!r.gmail_email.is_empty() && !r.gmail_app_password.is_empty());
    l.set_gmail_enabled(r.gmail_enabled);
    l.set_gmail_email(r.gmail_email.clone().into());
    l.set_caffeine(r.caffeine);
    l.set_hotkey_layout(r.hotkey_layout);
    l.set_hotkey_word(r.hotkey_word);
    l.set_hotkey_ocr(r.hotkey_ocr);
    l.set_hotkey_picker(r.hotkey_picker);
    l.set_hotkey_clipboard(r.hotkey_clipboard);
}

const GAMING: &str = "Игровой";
const STREAM: &str = "Стрим / Медиа";

type MailState = Option<(String, String)>;
fn gmail_state(r: &Rules) -> MailState {
    (r.gmail_enabled && !r.gmail_email.is_empty() && !r.gmail_app_password.is_empty())
        .then(|| (r.gmail_email.clone(), r.gmail_app_password.clone()))
}

fn switch_profile(app: &AppWindow, name: &str) {
    if app.global::<Live>().get_active_profile() != name {
        app.global::<Live>().invoke_select_profile(name.into());
    }
}

/// Applies profile volume and blur one at a time and restores blur on exit.
fn profile_effects(
    app: &AppWindow,
    rt: &Handle,
    rules_tx: watch::Sender<(Rules, String)>,
) -> (tokio::sync::oneshot::Sender<()>, JoinHandle<()>) {
    let (send, mut recv) = watch::channel(None::<(String, Option<u8>, bool, bool)>);
    let weak = app.as_weak();
    app.global::<Live>().on_apply_profile(move |name, volume| {
        let Some(app) = weak.upgrade() else { return };
        let l = app.global::<Live>();
        rules_tx.send_modify(|state| state.1 = name.to_string());
        send.send_replace(Some((
            name.to_string(),
            u8::try_from(volume).ok(),
            l.get_performance() && name == GAMING,
            l.get_stream_mic() && name == STREAM,
        )));
    });
    let weak = app.as_weak();
    let (stop, mut stopping) = tokio::sync::oneshot::channel();
    let worker = rt.spawn(async move {
        let mut saved = None;
        loop {
            tokio::select! {
                biased;
                _ = &mut stopping => break,
                changed = recv.changed() => if changed.is_err() { break },
            }
            let Some((name, volume, no_blur, unmute)) = recv.borrow_and_update().clone() else {
                continue;
            };
            let sound = crate::profiles::dispatch(&Linux, volume, unmute).await;
            let blur = crate::profiles::blur(&Linux, no_blur, &mut saved).await;
            let result = match (sound, blur) {
                (Ok(a), Ok(b)) => Ok([crate::tr!("Профиль «{}»", name), a, b]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ")),
                (Err(e), _) | (_, Err(e)) => Err(crate::tr!("Профиль «{}»: {}", name, e)),
            };
            let _ = weak.upgrade_in_event_loop(move |a| toast(&a, result));
        }
        if let Err(e) = crate::profiles::blur(&Linux, false, &mut saved).await {
            eprintln!("Hyprland: {e}");
        }
    });
    (stop, worker)
}

fn wire_text_actions(app: &AppWindow, rt: &Handle) {
    let live = app.global::<Live>();
    let job = Rc::new(RefCell::new(None::<JoinHandle<()>>));
    let cancel = job.clone();
    live.on_cancel_text(move || {
        if let Some(task) = cancel.borrow_mut().take() {
            task.abort();
        }
    });
    let weak = app.as_weak();
    let handle = rt.clone();
    live.on_text_action(move |action| {
        let Some(app) = weak.upgrade() else { return };
        let l = app.global::<Live>();
        let source = l.get_clip_original().to_string();
        if action != 0 && (l.get_text_busy() || !l.get_text_mode() || source.is_empty()) {
            return;
        }
        l.invoke_clear_preview();
        l.set_text_mode(true);
        l.set_text_busy(true);
        if action != 0 {
            l.set_clip_original(source.clone().into());
        }
        let id = l.get_clip_generation();
        let model = l.get_model_name().to_string();
        let english = crate::lang::english();
        let target = weak.clone();
        let task = handle.spawn(async move {
            let result = if action == 0 {
                automations::text_source().await
            } else {
                crate::intelligence::text::process(model, action, english, source).await
            };
            let _ = target.upgrade_in_event_loop(move |a| {
                let l = a.global::<Live>();
                if id != l.get_clip_generation() {
                    return;
                }
                l.set_text_busy(false);
                match result {
                    Ok(text) if action == 0 => l.set_clip_original(text.into()),
                    Ok(text) => l.set_clip_result(text.into()),
                    Err(e) => {
                        l.invoke_clear_preview();
                        toast(&a, Err(e));
                        return;
                    }
                }
                let w = a.as_weak();
                slint::Timer::single_shot(Duration::from_secs(120), move || {
                    if let Some(a) = w.upgrade() {
                        let l = a.global::<Live>();
                        if l.get_clip_generation() == id {
                            l.invoke_clear_preview();
                        }
                    }
                });
            });
        });
        *job.borrow_mut() = Some(task);
    });
}

fn one_click_tools(app: &AppWindow, rt: &Handle) {
    wire_text_actions(app, rt);
    let l = app.global::<Live>();
    let (weak, handle) = (app.as_weak(), rt.clone());
    l.on_preview_clip(move || {
        let Some(a) = weak.upgrade() else { return };
        let l = a.global::<Live>();
        l.invoke_clear_preview();
        let id = l.get_clip_generation();
        let app = weak.clone();
        handle.spawn(async move {
            let result = automations::preview().await;
            let _ = app.upgrade_in_event_loop(move |a| {
                let live = a.global::<Live>();
                if live.get_clip_generation() != id {
                    return;
                }
                let (old, new, url) = match result {
                    Ok(v) => v,
                    Err(e) => return toast(&a, Err(e)),
                };
                live.set_clip_original(old.into());
                live.set_clip_result(new.into());
                live.set_clip_url(url);
                let w = a.as_weak();
                slint::Timer::single_shot(Duration::from_secs(20), move || {
                    if let Some(a) = w.upgrade() {
                        let l = a.global::<Live>();
                        if l.get_clip_generation() == id {
                            l.invoke_clear_preview();
                        }
                    }
                });
            });
        });
    });
    let (weak, handle) = (app.as_weak(), rt.clone());
    l.on_clip(move |url, preview| {
        let Some(a) = weak.upgrade() else { return };
        let l = a.global::<Live>();
        if preview && l.get_clip_result().is_empty() {
            return;
        }
        let replacement = (preview && l.get_text_mode()).then(|| l.get_clip_result().to_string());
        let expected = preview.then(|| l.get_clip_original().to_string());
        l.invoke_clear_preview();
        let app = weak.clone();
        let rt = handle.clone();
        handle.spawn(async move {
            let generated = replacement.is_some();
            let result = match (expected, replacement) {
                (Some(old), Some(new)) => automations::replace_text(old, new).await,
                (original, _) => automations::clipboard(url, original).await,
            };
            let _ = app.upgrade_in_event_loop(move |a| {
                let change = match result {
                    Ok(change) => change,
                    Err(e) => return toast(&a, Err(e)),
                };
                toast(
                    &a,
                    Ok(crate::lang::t(if generated {
                        "Результат в буфере"
                    } else if url {
                        "Ссылка очищена от меток"
                    } else {
                        "Раскладка в буфере исправлена, вставьте текст"
                    })
                    .into()),
                );
                if let Some(change) = change {
                    let live = a.global::<Live>();
                    let id = live.get_toast_id();
                    live.set_can_undo(true);
                    let weak = a.as_weak();
                    let mut pending = Some(change);
                    live.on_undo_clip(move || {
                        let Some(app) = weak.upgrade() else { return };
                        let l = app.global::<Live>();
                        if l.get_toast_id() != id || !l.get_toast_open() {
                            return;
                        }
                        if let Some(change) = pending.take() {
                            l.set_can_undo(false);
                            report(&rt, &weak, change.undo());
                        }
                    });
                }
            });
        });
    });
    let (weak, handle) = (app.as_weak(), rt.clone());
    l.on_strip_formatting(move || {
        report(&handle, &weak, automations::strip_clipboard_formatting());
    });
    let (weak, handle) = (app.as_weak(), rt.clone());
    l.on_run_ocr(move || report(&handle, &weak, automations::ocr_region_cli()));

    let (weak, handle) = (app.as_weak(), rt.clone());
    l.on_run_color_picker(move || {
        let app = weak.clone();
        report(&handle, &weak, async move {
            let hex = automations::pick_color_hex().await?;
            let shown = hex.clone();
            let _ = app.upgrade_in_event_loop(move |a| {
                let g = a.global::<Live>();
                if let Some((red, green, blue)) = parse_hex_rgb(&shown) {
                    g.set_picked_color(slint::Color::from_rgb_u8(red, green, blue));
                }
                g.set_picked_hex(shown.into());
            });
            Ok(crate::tr!("Цвет {} скопирован", hex))
        });
    });

    let (weak, handle) = (app.as_weak(), rt.clone());
    l.on_copy_otp(move || {
        let Some(app) = weak.upgrade() else { return };
        let code = app.global::<Live>().get_otp_code().to_string();
        report(&handle, &weak, async move {
            automations::copy_text(&code, true).await?;
            Ok(crate::lang::t("Код скопирован").into())
        });
    });
    let weak = app.as_weak();
    l.on_clear_otp(move || {
        if let Some(app) = weak.upgrade() {
            app.global::<Live>().set_otp_code("".into());
        }
    });
}

/// What is left to read on the page after work that brought no file.
fn ending(error: &str, stopped: bool, part: f32) -> String {
    if !stopped {
        crate::tr!("Не получилось: {}", error)
    } else if part > 0.0 {
        crate::tr!("Остановлено на {}%", (part * 100.0).round())
    } else {
        crate::lang::t(converter::STOPPED).into()
    }
}

fn converter_tools(app: &AppWindow, rt: &Handle, config: Arc<Mutex<AppConfig>>) -> Jobs {
    let l = app.global::<Live>();
    let (weak, handle) = (app.as_weak(), rt.clone());
    let seen = RefCell::new((slint::SharedString::new(), -1));
    // Number of the task on screen: a late result of an earlier one is not shown as its own.
    let task = Arc::new(AtomicU64::new(0));
    let current = task.clone();
    l.on_preview(move |source, format| {
        if let Some(app) = weak.upgrade() {
            let before = seen.replace((source.clone(), format));
            if before != (source.clone(), format) {
                // Another task: what was made before is no longer its result.
                let l = app.global::<Live>();
                current.fetch_add(1, Ordering::Relaxed);
                l.set_converted(false);
                l.set_has_result_image(false);
                l.set_job_note("".into());
                if before.0 != source {
                    l.set_has_source_image(false);
                    let kind = std::path::Path::new(source.as_str())
                        .extension()
                        .map(|e| e.to_string_lossy().to_uppercase())
                        .filter(|e| e.chars().count() <= 5)
                        .unwrap_or_default();
                    l.set_source_kind(kind.into());
                    if !source.is_empty() {
                        show_picture(&handle, &weak, source.to_string(), None);
                    }
                }
            }
            let path = converter::output(std::path::Path::new(source.as_str()), format as usize)
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            let l = app.global::<Live>();
            let part = |p: Option<&std::ffi::OsStr>| -> slint::SharedString {
                p.unwrap_or_default().to_string_lossy().as_ref().into()
            };
            let target = std::path::Path::new(&path);
            l.set_source_name(part(std::path::Path::new(source.as_str()).file_name()));
            l.set_destination_name(part(target.file_name()));
            l.set_destination_folder(part(target.parent().map(|p| p.as_os_str())));
            l.set_destination(path.into());
        }
    });
    let weak = app.as_weak();
    let saved = config.lock().unwrap().options.media_dir.clone();
    rt.spawn(async move {
        let dir = if saved.is_empty() {
            converter::default_media_dir().await
        } else {
            saved
        };
        let (downloader, ffmpeg) = tokio::join!(
            Linux.run("yt-dlp", &["--version"]),
            Linux.run("ffmpeg", &["-version"])
        );
        let _ = weak.upgrade_in_event_loop(move |a| {
            let g = a.global::<Live>();
            g.set_media_dir(dir.into());
            g.set_has_ytdlp(downloader.is_ok());
            g.set_has_ffmpeg(ffmpeg.is_ok());
        });
    });

    let (weak, handle) = (app.as_weak(), rt.clone());
    l.on_probe_media(move |url| {
        let Some(app) = weak.upgrade() else { return };
        let l = app.global::<Live>();
        if l.get_media_probing() {
            return;
        }
        l.set_media_probing(true);
        l.set_media_probed(url.clone());
        l.set_media_preview_title("".into());
        l.set_media_preview_meta("".into());
        let w = weak.clone();
        handle.spawn(async move {
            let result = crate::media::probe_url(&url).await;
            let _ = w.upgrade_in_event_loop(move |a| {
                let l = a.global::<Live>();
                l.set_media_probing(false);
                if l.get_media_probed() != url {
                    return; // The link was edited: the answer is about another video.
                }
                match result {
                    Ok(info) => {
                        l.set_media_preview_title(info.title.into());
                        l.set_media_preview_meta(info.meta.into());
                    }
                    Err(e) => toast(&a, Err(e)),
                }
            });
        });
    });

    let (weak, handle) = (app.as_weak(), rt.clone());
    l.on_pick_media_dir(move || {
        let w = weak.clone();
        handle.spawn(async move {
            let picked = converter::dir_picker().await;
            let _ = w.upgrade_in_event_loop(move |a| match picked {
                Ok(Some(dir)) => a.global::<Live>().set_media_dir(dir.into()),
                Ok(None) => {}
                Err(e) => toast(&a, Err(e)),
            });
        });
    });
    let (weak, handle) = (app.as_weak(), rt.clone());
    l.on_pick(move || {
        let w = weak.clone();
        handle.spawn(async move {
            let picked = converter::picker().await;
            let _ = w.upgrade_in_event_loop(move |a| match picked {
                Ok(Some(file)) => a.global::<Live>().set_source(file.into()),
                Ok(None) => {}
                Err(e) => toast(&a, Err(e)),
            });
        });
    });
    let (weak, handle) = (app.as_weak(), rt.clone());
    l.on_folder(move |path| {
        let w = weak.clone();
        handle.spawn(async move {
            let Some(dir) = std::path::Path::new(path.as_str())
                .parent()
                .and_then(|d| d.to_str())
            else {
                return;
            };
            let opened = if std::path::Path::new(dir).is_dir() {
                Linux.launch("xdg-open", &[dir]).await
            } else {
                Err(crate::tr!("Папки больше нет: {}", dir))
            };
            if let Err(e) = opened {
                let _ = w.upgrade_in_event_loop(move |a| toast(&a, Err(e)));
            }
        });
    });

    let jobs = Jobs::default();
    let all = jobs.clone();
    let stop = jobs.cancel.clone();
    l.on_cancel_job(move || stop.notify_waiters());
    let (weak, handle) = (app.as_weak(), rt.clone());
    l.on_start(move |download, input, format, quality| {
        let Some(app) = weak.upgrade() else { return };
        let l = app.global::<Live>();
        if l.get_working() {
            return;
        }
        l.set_working(true);
        l.set_working_download(download);
        l.set_job_note("".into());
        l.set_fraction(0.);
        l.set_media_speed("".into());
        l.set_media_eta("".into());
        let folder = download.then(|| l.get_media_dir().to_string());
        if let Some(folder) = &folder {
            let mut cfg = config.lock().unwrap();
            if cfg.options.media_dir != *folder {
                let mut next = cfg.clone();
                next.options.media_dir = folder.clone();
                // Only a convenience for the next launch; the download does not depend on it.
                if next.save().is_ok() {
                    *cfg = next;
                }
            }
        }
        let (w, jobs, rt) = (weak.clone(), jobs.clone(), handle.clone());
        let mine = (!download).then(|| {
            let number = task.fetch_add(1, Ordering::Relaxed) + 1;
            l.set_converted(false);
            l.set_has_result_image(false);
            (task.clone(), number)
        });
        handle.spawn(async move {
            let running = jobs.running.lock().await;
            let progress = |fraction, speed: Option<String>, eta: Option<String>| {
                let _ = w.upgrade_in_event_loop(move |a| {
                    let l = a.global::<Live>();
                    l.set_fraction(fraction);
                    if let Some(s) = speed {
                        l.set_media_speed(s.into());
                    }
                    if let Some(e) = eta {
                        l.set_media_eta(e.into());
                    }
                });
            };
            let job = converter::Job {
                input: input.to_string(),
                format: format as usize,
                quality: quality as usize,
                folder,
            };
            let result = converter::run(job, jobs.cancel.notified(), progress).await;
            drop(running);
            let _ = w.upgrade_in_event_loop(move |a| {
                let l = a.global::<Live>();
                let part = l.get_fraction();
                l.set_working(false);
                l.set_fraction(0.);
                let path = match result {
                    Ok(path) => path,
                    Err(e) => {
                        // Stopped by the user is an answer, not a mistake.
                        let stopped = e == crate::lang::t(converter::STOPPED);
                        l.set_job_download(download);
                        l.set_job_failed(!stopped);
                        l.set_job_note(ending(&e, stopped, part).into());
                        if !stopped {
                            toast(&a, Err(e));
                        }
                        return;
                    }
                };
                if let Some((task, number)) = mine
                    && task.load(Ordering::Relaxed) == number
                {
                    l.set_converted(true);
                    show_picture(&rt, &a.as_weak(), path.clone(), Some((task, number)));
                }
                let old = if download {
                    l.get_downloads()
                } else {
                    l.get_conversions()
                };
                let row = FileRow {
                    name: std::path::Path::new(&path)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default()
                        .into(),
                    size: std::fs::metadata(&path)
                        .map(|m| crate::telemetry::format_size(m.len()))
                        .unwrap_or_default()
                        .into(),
                    path: path.into(),
                };
                // Put in front of the others, so only the new line has to arrive.
                if let Some(rows) = old.as_any().downcast_ref::<VecModel<FileRow>>() {
                    rows.insert(0, row);
                    while rows.row_count() > 8 {
                        rows.remove(8);
                    }
                } else if download {
                    l.set_downloads(model([row]));
                } else {
                    l.set_conversions(model([row]));
                }
                toast(&a, Ok(crate::lang::t("Файл готов").into()));
            });
        });
    });
    all
}

/// Shows the source or, with the number of its task, the result of a conversion.
fn show_picture(
    rt: &Handle,
    app: &slint::Weak<AppWindow>,
    path: String,
    result: Option<(Arc<AtomicU64>, u64)>,
) {
    let app = app.clone();
    rt.spawn(async move {
        let file = std::path::PathBuf::from(&path);
        let Some(t) = converter::thumbnail(&file).await else {
            return;
        };
        let size = std::fs::metadata(&file)
            .map(|m| crate::telemetry::format_size(m.len()))
            .unwrap_or_default();
        let _ = app.upgrade_in_event_loop(move |a| {
            let l = a.global::<Live>();
            // Another file or format may have been chosen meanwhile.
            let wanted = match &result {
                Some((task, number)) => task.load(Ordering::Relaxed) == *number,
                None => l.get_source() == path.as_str(),
            };
            if !wanted {
                return;
            }
            let pixels = slint::SharedPixelBuffer::clone_from_slice(&t.rgba, t.width, t.height);
            let image = slint::Image::from_rgba8(pixels);
            if result.is_some() {
                l.set_result_image(image);
                l.set_result_size(size.into());
                l.set_has_result_image(true);
            } else {
                l.set_source_image(image);
                l.set_source_size(size.into());
                l.set_has_source_image(true);
            }
        });
    });
}

fn parse_hex_rgb(hex: &str) -> Option<(u8, u8, u8)> {
    let n = u32::from_str_radix(hex.strip_prefix('#').filter(|h| h.len() == 6)?, 16).ok()?;
    Some(((n >> 16) as u8, (n >> 8) as u8, n as u8))
}

/// Copies a sign-in code, shows it for a minute, then removes it from screen and clipboard.
fn publish_code(
    rt: &Handle,
    app: slint::Weak<AppWindow>,
    last: CopiedCode,
    code: String,
    source: String,
) {
    rt.spawn(async move {
        *last.lock().unwrap() = Some(code.clone());
        let copied = automations::copy_text(&code, true).await;
        let shown = code.clone();
        let _ = app.upgrade_in_event_loop(move |a| {
            let g = a.global::<Live>();
            g.set_otp_code(shown.into());
            g.set_otp_source(source.into());
            toast(
                &a,
                copied.map(|()| crate::lang::t("Код входа скопирован на минуту").into()),
            );
        });
        tokio::time::sleep(Duration::from_secs(60)).await;
        automations::forget_copied(&code).await;
        last.lock().unwrap().take_if(|c| *c == code);
        let _ = app.upgrade_in_event_loop(move |a| {
            let g = a.global::<Live>();
            if g.get_otp_code() == code.as_str() {
                g.set_otp_code("".into());
            }
        });
    });
}

async fn watch_mail(
    app: slint::Weak<AppWindow>,
    rt: Handle,
    copied: CopiedCode,
    mut account: watch::Receiver<MailState>,
) {
    // The first check only remembers the newest message: codes that arrived before NEXUS
    // started are stale and must not replace the clipboard.
    let mut last: Option<u32> = None;
    let mut failures = 0u32;
    let mut offline;
    let mut just_saved = false;
    loop {
        let Some((email, password)) = account.borrow_and_update().clone() else {
            (last, failures) = (None, 0);
            if account.changed().await.is_err() {
                break;
            }
            just_saved = true;
            continue;
        };
        match automations::mail::unread_since(&email, &password, last).await {
            Ok(news) => {
                (failures, offline) = (0, false);
                last = Some(news.last);
                if std::mem::take(&mut just_saved) {
                    let _ = app.upgrade_in_event_loop(|a| {
                        let text =
                            crate::lang::t("Вход выполнен, почта проверяется раз в 30 секунд");
                        toast(&a, Ok(text.into()));
                    });
                }
                let code = news
                    .texts
                    .iter()
                    .find_map(|text| automations::otp::extract_otp(text));
                if let Some(code) = code {
                    publish_code(&rt, app.clone(), copied.clone(), code, "Gmail".into());
                }
            }
            Err(e) => {
                failures += 1;
                offline = e == crate::lang::t(automations::mail::OFFLINE);
                // Codes that came while the network was down are stale by now.
                if offline {
                    last = None;
                }
                if failures == 1 {
                    let _ = app.upgrade_in_event_loop(move |a| toast(&a, Err(e)));
                }
            }
        }
        // Back off after errors so a wrong password does not lock the account.
        // A missing network is no reason to wait long: it comes back at any moment.
        let steps = if offline { 0 } else { failures.min(5) };
        let pause = Duration::from_secs(30 * (1 << steps));
        tokio::select! {
            res = account.changed() => {
                if res.is_err() { break; }
                (last, failures, just_saved) = (None, 0, true);
            }
            _ = tokio::time::sleep(pause) => {}
        }
    }
}

/// Night profile and the GPU load warning.
async fn watch_schedule(app: slint::Weak<AppWindow>, mut rx: watch::Receiver<(Rules, String)>) {
    let mut was_night = false;
    let mut enabled = false;
    loop {
        let rules = rx.borrow_and_update().0.clone();
        if rules.night != enabled {
            enabled = rules.night;
            was_night = false;
        }
        let hour = crate::telemetry::local_hour();
        let night = rules.night && !(7..23).contains(&hour);
        let switch = night && !was_night;
        was_night = night;
        let gpu = rules.gpu;
        let alive = app.upgrade_in_event_loop(move |a| {
            if switch {
                switch_profile(&a, "Ночной");
            }
            let l = a.global::<Live>();
            l.set_alert(
                gpu && !l.get_quiet()
                    && !l.get_paused()
                    && a.global::<Telemetry>().get_gpu() >= 95.,
            );
        });
        if alive.is_err() {
            break;
        }
        let idle = !(rules.night || rules.gpu);
        tokio::select! {
            changed = rx.changed() => if changed.is_err() { break },
            _ = tokio::time::sleep(Duration::from_secs(10)), if !idle => {}
        }
    }
}
