//! Profiles, audio, player, file attachment and one-shot actions.
use super::*;
use crate::{
    actions::{self, Linux, Runner},
    audio::{self, Change},
    config::Profile,
    media,
};
use slint::Model;
use tokio::{runtime::Handle, sync::mpsc};

pub(super) fn show_profiles(app: &AppWindow, cfg: &AppConfig) {
    const ICONS: [&str; 5] = ["gamepad", "briefcase", "moon", "terminal", "media"];
    let l = app.global::<Live>();
    l.set_quiet(cfg.active().is_some_and(|p| p.quiet));
    l.set_active_profile(cfg.active_profile.clone().into());
    l.set_profile_title(crate::lang::t(&cfg.active_profile).into());
    let place = cfg
        .profiles()
        .iter()
        .position(|p| p.name == cfg.active_profile);
    l.set_active_index(place.map_or(-1, |i| i as i32));
    l.set_profiles(model(cfg.profiles().into_iter().enumerate().map(
        |(i, p)| Preset {
            title: crate::lang::t(&p.name).into(),
            name: p.name.into(),
            description: crate::lang::t(&p.description).into(),
            icon: ICONS.get(i).copied().unwrap_or("layers").into(),
            volume: p.volume.map_or(-1, i32::from),
            quiet: p.quiet,
            reduced: p.reduced,
            custom: i >= ICONS.len(),
        },
    )));
    preferences::apply(app, cfg);
}

enum Edit {
    Select(String),
    Create(Profile),
    Remove(String),
}

pub(super) fn profiles(
    app: &AppWindow,
    config: Arc<Mutex<AppConfig>>,
    save: impl Fn(&AppConfig) -> std::io::Result<()> + Clone + 'static,
) {
    show_profiles(app, &config.lock().unwrap());
    let weak = app.as_weak();
    let edit = move |op: Edit| {
        let Some(app) = weak.upgrade() else { return };
        let l = app.global::<Live>();
        let next = {
            let mut cfg = config.lock().unwrap();
            let mut next = cfg.clone();
            let selected = matches!(op, Edit::Select(_));
            let creating = matches!(op, Edit::Create(_));
            let result = match op {
                Edit::Select(name) => next.select(&name),
                Edit::Remove(name) => next.delete(&name),
                Edit::Create(p) => next.add(p),
            }
            .and_then(|()| save(&next).map_err(|e| crate::tr!("Не удалось сохранить: {}", e)));
            if let Err(e) = result {
                if creating {
                    l.set_profile_error(e.into());
                } else {
                    toast(&app, Err(e));
                }
                return;
            }
            let activate = selected || cfg.active_profile != next.active_profile;
            *cfg = next.clone();
            activate.then_some(next.clone()).ok_or(next)
        };
        l.set_profile_error("".into());
        l.set_editing(false);
        match next {
            Ok(cfg) => {
                show_profiles(&app, &cfg);
                let volume = cfg.active().and_then(|p| p.volume);
                l.invoke_apply_profile(cfg.active_profile.into(), volume.map_or(-1, i32::from));
            }
            Err(cfg) => show_profiles(&app, &cfg),
        }
    };
    let l = app.global::<Live>();
    let select = edit.clone();
    l.on_select_profile(move |name| select(Edit::Select(name.into())));
    let remove = edit.clone();
    l.on_remove(move |name| remove(Edit::Remove(name.into())));
    l.on_create(move |p| {
        edit(Edit::Create(Profile {
            name: p.name.into(),
            description: p.description.into(),
            volume: u8::try_from(p.volume).ok(),
            quiet: p.quiet,
            reduced: p.reduced,
        }))
    });
}

pub(super) fn channel(c: audio::Channel) -> Channel {
    let (volume, muted) = c.level.unwrap_or((-1, false));
    let (ids, names): (Vec<i32>, Vec<slint::SharedString>) = c
        .devices
        .into_iter()
        .map(|(id, name)| (id as i32, name.into()))
        .unzip();
    Channel {
        ids: model(ids),
        devices: model(names),
        index: c.selected.map_or(-1, |n| n as i32),
        volume,
        muted,
    }
}

/// While a control moves, only one command is on its way: the next one takes the place reached by
/// then, and the last of all is sent when the hand lets go.
fn glide(tx: &mpsc::Sender<Control>, command: Control) {
    if tx.capacity() == tx.max_capacity() {
        let _ = tx.try_send(command);
    }
}

/// Fresh models never compare equal, and replacing one closes an open device menu.
fn same_channel(a: &Channel, b: &Channel) -> bool {
    a.index == b.index
        && a.volume == b.volume
        && a.muted == b.muted
        && a.ids.iter().eq(b.ids.iter())
        && a.devices.iter().eq(b.devices.iter())
}

enum Control {
    Mix(i32, String, i32),
    Audio(bool, Change),
    Player(String, i32),
}

/// Runs audio and player commands one at a time and polls only the page on screen.
async fn controls(
    weak: slint::Weak<AppWindow>,
    mut view: watch::Receiver<View>,
    mut rx: mpsc::Receiver<Control>,
) {
    loop {
        let now = *view.borrow();
        let mut error = None;
        tokio::select! {
            changed = view.changed() => if changed.is_err() { break },
            command = rx.recv() => {
                error = match command {
                    None => break,
                    Some(Control::Mix(id, name, v)) => audio::mix(&Linux, id, &name, v).await,
                    Some(Control::Audio(mic, change)) => audio::change(&Linux, mic, change).await,
                    Some(Control::Player(id, verb)) => media::control(&Linux, &id, verb).await,
                }
                .err();
            }
            _ = tokio::time::sleep(Duration::from_secs(2)),
                if now.visible && matches!(now.page, 1 | 6) => {}
        }
        // More is waiting: reading everything again would only hold it up.
        if !rx.is_empty() && error.is_none() {
            continue;
        }
        let now = *view.borrow_and_update();
        if let Some(e) = error {
            let _ = weak.upgrade_in_event_loop(move |a| toast(&a, Err(e)));
        }
        match now {
            View {
                visible: true,
                page: 1,
                ..
            } => refresh_audio(&weak).await,
            View {
                visible: true,
                page: 6,
                ..
            } => refresh_player(&weak).await,
            _ => {}
        }
    }
}

/// The tools answer in English; the only failure they share is worth a plain sentence.
fn audio_problem(error: &str) -> String {
    let text = error.to_lowercase();
    if text.contains("connect") {
        crate::lang::t("Звуковой сервер не отвечает").into()
    } else {
        crate::tr!("Не удалось прочитать звук: {}", error)
    }
}

async fn refresh_audio(weak: &slint::Weak<AppWindow>) {
    let (devices, streams) = tokio::join!(audio::read(&Linux), audio::list(&Linux));
    let _ = weak.upgrade_in_event_loop(move |app| {
        let l = app.global::<Live>();
        let problem = |e: Option<&String>| e.map(|e| audio_problem(e)).unwrap_or_default();
        l.set_mixer(problem(streams.as_ref().err()).into());
        desk::show(&app, streams.unwrap_or_default());
        l.set_audio_state(problem(devices.as_ref().err()).into());
        let [output, input] = devices.unwrap_or_default().map(channel);
        if !same_channel(&output, &l.get_output()) {
            l.set_output(output);
        }
        if !same_channel(&input, &l.get_input()) {
            l.set_input(input);
        }
    });
}

async fn refresh_player(weak: &slint::Weak<AppWindow>) {
    let result = media::read(&Linux).await;
    let _ = weak.upgrade_in_event_loop(move |app| {
        let l = app.global::<Live>();
        l.set_media_state(result.as_ref().err().cloned().unwrap_or_default().into());
        let track = result.ok().flatten();
        let field = |get: fn(&media::Track) -> &String| -> slint::SharedString {
            track.as_ref().map(get).cloned().unwrap_or_default().into()
        };
        l.set_instance(field(|t| &t.player));
        l.set_player(field(|t| &t.name));
        l.set_playback(field(|t| &t.status));
        l.set_title(field(|t| &t.title));
        l.set_artist(field(|t| &t.artist));
    });
}

/// Keeps the level meter running only while the audio page is on screen.
async fn meter(weak: slint::Weak<AppWindow>, mut view: watch::Receiver<View>) {
    let wanted = |v: &View| (v.visible && v.page == 1).then_some(v.mic);
    loop {
        let current = wanted(&view.borrow_and_update());
        if let Some(mic) = current {
            let (stop, stopped) = watch::channel(false);
            let w = weak.clone();
            let run = audio::stream_levels(
                mic,
                move |left, right, db_left, db_right, active| {
                    let _ = w.upgrade_in_event_loop(move |a| {
                        let l = a.global::<Live>();
                        l.set_vu_left(left);
                        l.set_vu_right(right);
                        l.set_vu_db_left(db_left.into());
                        l.set_vu_db_right(db_right.into());
                        l.set_vu_active(active);
                    });
                },
                stopped,
            );
            tokio::pin!(run);
            let mut ended = false;
            loop {
                tokio::select! {
                    _ = &mut run, if !ended => ended = true,
                    // The sound server may have been restarted: try again.
                    _ = tokio::time::sleep(Duration::from_secs(5)), if ended => break,
                    changed = view.changed() => {
                        if changed.is_err() || wanted(&view.borrow_and_update()) != current {
                            break;
                        }
                    }
                }
            }
            if !ended {
                let _ = stop.send(true);
                run.await;
            }
        } else if view.changed().await.is_err() {
            break;
        }
        if view.has_changed().is_err() {
            break;
        }
    }
}

pub(super) fn connect(
    app: &AppWindow,
    rt: &Handle,
    models: Arc<Notify>,
    config: Arc<Mutex<AppConfig>>,
    view: watch::Receiver<View>,
) -> tools::Shutdown {
    let l = app.global::<Live>();
    let (tx, rx) = mpsc::channel(12);
    rt.spawn(controls(app.as_weak(), view.clone(), rx));
    rt.spawn(meter(app.as_weak(), view));

    let gliding = tx.clone();
    l.on_glide(move |mic, v| glide(&gliding, Control::Audio(mic, Change::Volume(v))));
    let gliding = tx.clone();
    l.on_glide_mix(move |voice, v| {
        glide(&gliding, Control::Mix(voice.id, voice.name.into(), v));
    });
    let send = {
        let weak = app.as_weak();
        move |command: Control| {
            if tx.try_send(command).is_err()
                && let Some(app) = weak.upgrade()
            {
                toast(
                    &app,
                    Err(crate::lang::t("Предыдущая команда ещё выполняется").into()),
                );
            }
        }
    };
    let mix = send.clone();
    l.on_mix(move |voice, v| mix(Control::Mix(voice.id, voice.name.into(), v)));
    let weak = app.as_weak();
    l.on_open_voice(move |name| {
        if let Some(app) = weak.upgrade() {
            desk::unfold(&app, &name);
        }
    });
    let (weak, player) = (app.as_weak(), send.clone());
    l.on_media(move |verb| {
        if let Some(app) = weak.upgrade() {
            player(Control::Player(
                app.global::<Live>().get_instance().into(),
                verb,
            ));
        }
    });
    let weak = app.as_weak();
    l.on_audio(move |mic, kind, value| {
        let Some(app) = weak.upgrade() else { return };
        let l = app.global::<Live>();
        let change = match kind {
            0 => Change::Volume(value),
            1 => Change::Mute,
            _ => {
                let c = if mic { l.get_input() } else { l.get_output() };
                let i = value as usize;
                let (Some(id), Some(name)) = (c.ids.row_data(i), c.devices.row_data(i)) else {
                    return;
                };
                Change::Default(id as u32, name.into())
            }
        };
        send(Control::Audio(mic, change));
    });

    let (weak, runtime) = (app.as_weak(), rt.clone());
    l.on_action(move |id| {
        let Some(app) = weak.upgrade() else { return };
        let l = app.global::<Live>();
        // Opening a window takes no time and must not wait for a long check.
        let opens = matches!(id, 3 | 5);
        if !opens && l.get_action_busy() {
            return;
        }
        if !opens {
            l.set_action_busy(true);
            l.set_action_id(id);
        }
        let weak = weak.clone();
        runtime.spawn(async move {
            let result = actions::execute(&Linux, id).await;
            let _ = weak.upgrade_in_event_loop(move |app| {
                if !opens {
                    app.global::<Live>().set_action_busy(false);
                }
                toast(&app, result);
            });
        });
    });

    let (weak, runtime) = (app.as_weak(), rt.clone());
    l.on_attach_file(move || {
        let w = weak.clone();
        runtime.spawn(async move {
            let picked = match crate::converter::picker().await {
                Ok(Some(file)) => std::path::PathBuf::from(file),
                Ok(None) => return,
                Err(e) => {
                    let _ = w.upgrade_in_event_loop(move |a| toast(&a, Err(e)));
                    return;
                }
            };
            let name = picked
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let text = tokio::task::spawn_blocking(move || read_text_attachment(&picked))
                .await
                .unwrap_or_else(|_| Err(crate::lang::t("Не удалось прочитать файл").into()));
            let _ = w.upgrade_in_event_loop(move |a| match text {
                Ok(text) => {
                    let l = a.global::<Live>();
                    l.set_attachment_name(name.into());
                    l.set_attachment_text(text.into());
                }
                Err(e) => toast(&a, Err(e)),
            });
        });
    });
    let weak = app.as_weak();
    l.on_clear_attachment(move || {
        if let Some(app) = weak.upgrade() {
            let l = app.global::<Live>();
            l.set_attachment_name("".into());
            l.set_attachment_text("".into());
        }
    });

    show_tools(app, rt);
    chat::wire(app, rt, models, config.clone());
    tools::wire(app, rt, config)
}

/// Looks for the external programs and lists them on the settings page.
pub(super) fn show_tools(app: &AppWindow, rt: &Handle) {
    let weak = app.as_weak();
    rt.spawn(async move {
        let found = find_tools().await;
        let missing = found.iter().filter(|(_, _, found)| !found).count();
        let _ = weak.upgrade_in_event_loop(move |a| {
            a.global::<Live>().set_tools_missing(missing as i32);
            a.global::<Live>()
                .set_tools(model(found.into_iter().map(|(name, purpose, found)| {
                    Tool {
                        name: name.into(),
                        purpose: purpose.into(),
                        found,
                    }
                })));
        });
    });
}

/// Checks every external program and says what stops working without it.
async fn find_tools() -> Vec<(&'static str, &'static str, bool)> {
    let tools: [(&str, &[&str], &str); 8] = [
        (
            "wl-clipboard",
            &["wl-copy", "wl-paste"],
            crate::lang::t("буфер обмена и раскладка"),
        ),
        (
            "grim slurp",
            &["grim", "slurp"],
            crate::lang::t("снимки и текст с экрана"),
        ),
        (
            "tesseract",
            &["tesseract"],
            crate::lang::t("распознавание текста"),
        ),
        (
            "hyprpicker",
            &["hyprpicker"],
            crate::lang::t("цвет с экрана"),
        ),
        (
            "wireplumber, libpulse",
            &["wpctl", "pactl", "parec"],
            crate::lang::t("звук"),
        ),
        (
            "ffmpeg",
            &["ffmpeg", "ffprobe"],
            crate::lang::t("конвертер"),
        ),
        ("yt-dlp", &["yt-dlp"], crate::lang::t("загрузка видео")),
        (
            "playerctl",
            &["playerctl"],
            crate::lang::t("управление плеером"),
        ),
    ];
    let paths: Vec<_> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    let mut rows: Vec<_> = tools
        .iter()
        .map(|(name, bins, purpose)| {
            let found = bins
                .iter()
                .all(|bin| paths.iter().any(|dir| dir.join(bin).is_file()));
            (*name, *purpose, found)
        })
        .collect();
    if let Ok(langs) = Linux.run("tesseract", &["--list-langs"]).await {
        let russian = langs.lines().any(|l| l.trim() == "rus");
        rows.insert(
            3,
            (
                "tesseract-data-rus",
                crate::lang::t("русский текст с экрана"),
                russian,
            ),
        );
    }
    rows
}

fn read_text_attachment(path: &std::path::Path) -> std::result::Result<String, String> {
    use std::io::Read;
    const MAX_READ_BYTES: u64 = 65_536;
    const MAX_CHARS: usize = 6_000;

    let file =
        std::fs::File::open(path).map_err(|e| crate::tr!("Не удалось открыть файл: {}", e))?;
    let mut raw = Vec::new();
    file.take(MAX_READ_BYTES)
        .read_to_end(&mut raw)
        .map_err(|e| crate::tr!("Ошибка чтения файла: {}", e))?;
    if raw.contains(&0) {
        return Err(
            crate::lang::t("Бинарные файлы не поддерживаются — выберите текст или лог").into(),
        );
    }
    let text = String::from_utf8(raw).map_err(|_| {
        crate::lang::t("Файл не в кодировке UTF-8 — выберите текстовый файл").to_string()
    })?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(crate::lang::t("Выбранный файл пуст").into());
    }
    let mut out: String = trimmed.chars().take(MAX_CHARS).collect();
    if trimmed.chars().count() > MAX_CHARS {
        out.push_str(crate::lang::t("\n…[содержимое обрезано до 6000 символов]"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
