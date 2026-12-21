use super::*;
use crate::{
    actions::{self, Linux},
    audio::{self, Change},
    config::Profile,
    intelligence::{self, Message, Request},
    media,
};
use slint::Model;
use tokio::{
    runtime::Handle,
    sync::{mpsc, watch},
};

fn display_profiles(app: &AppWindow, cfg: &AppConfig) {
    if let Some(p) = cfg
        .profiles()
        .into_iter()
        .find(|p| p.name == cfg.active_profile)
    {
        let l = app.global::<Live>();
        l.set_quiet(p.quiet);
        l.set_details(
            format!(
                "{}   ·   Цель: {}   ·   Уведомления NEXUS: {}",
                p.focus,
                crate::profiles::level(&p.name)
                    .map(|n| format!("{n}%"))
                    .unwrap_or(p.audio),
                if p.quiet { "тихо" } else { "вкл." }
            )
            .into(),
        );
    }
    let list = cfg
        .profiles()
        .into_iter()
        .enumerate()
        .map(|(i, p)| Preset {
            name: p.name.into(),
            description: p.description.into(),
            audio: p.audio.into(),
            quiet: p.quiet,
            reduced: p.reduced,
            focus: p.focus.into(),
            custom: i >= 5,
            icon: ["bolt", "layers", "shield", "monitor", "media"]
                .get(i)
                .copied()
                .unwrap_or("layers")
                .into(),
        })
        .collect::<Vec<_>>();
    app.global::<Live>()
        .set_profiles(Rc::new(VecModel::from(list)).into());
    app.set_active_profile(cfg.active_profile.clone().into());
    app.global::<Theme>().set_reduced_motion(cfg.reduced_motion);
    if cfg.reduced_motion {
        UI_PLOT_ANIMATOR.with(|slot| {
            if let Some(anim) = slot.borrow().as_ref() {
                PlotAnimator::snap_now(anim, app)
            }
        });
    }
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
    display_profiles(app, &config.lock().unwrap());
    let weak = app.as_weak();
    let edit = move |op: Edit| {
        let Some(app) = weak.upgrade() else { return };
        let live = app.global::<Live>();
        let mut cfg = config.lock().unwrap();
        let mut next = cfg.clone();
        let activate = matches!(op, Edit::Select(_));
        let result = match op {
            Edit::Select(name) => next.select(&name),
            Edit::Remove(name) => next.delete(&name),
            Edit::Create(p) => next.add(p),
        }
        .and_then(|_| save(&next).map_err(|e| format!("Не удалось сохранить профиль: {e}")));
        if let Err(e) = result {
            live.set_profile_error(e.into());
            return;
        }
        let changed = cfg.active_profile != next.active_profile;
        *cfg = next.clone();
        drop(cfg);
        live.set_profile_error("".into());
        live.set_editing(false);
        display_profiles(&app, &next);
        if activate || changed {
            let night = next.active_profile == "Ночной";
            app.global::<Theme>()
                .set_preset(if night { 3 } else { next.options.theme.clamp(0, 3) });
            app.global::<Theme>()
                .set_tint(if night { 5 } else { next.options.accent.clamp(0, 5) });
            live.invoke_apply_profile(next.active_profile.into());
        }
    };
    let select = edit.clone();
    app.on_select_profile(move |name| select(Edit::Select(name.into())));
    let remove = edit.clone();
    app.global::<Live>()
        .on_remove(move |name| remove(Edit::Remove(name.into())));
    app.global::<Live>().on_create(move |p| {
        edit(Edit::Create(Profile {
            name: p.name.into(),
            description: p.description.into(),
            audio: p.audio.into(),
            focus: p.focus.into(),
            quiet: p.quiet,
            reduced: p.reduced,
        }))
    });
}

fn channel(c: audio::Channel) -> Channel {
    let (volume, muted) = c.level.unwrap_or((-1, false));
    let (ids, names): (Vec<_>, Vec<_>) = c
        .devices
        .into_iter()
        .map(|(id, name)| (id as i32, name.into()))
        .unzip();
    Channel {
        ids: Rc::new(VecModel::from(ids)).into(),
        devices: Rc::new(VecModel::from(names)).into(),
        index: c.selected.map_or(-1, |n| n as i32),
        volume,
        muted,
    }
}

enum Control {
    Mix(i32, String, i32),
    Preset(i32),
    Audio(bool, Change),
    Player(String, i32),
}

// One serialized worker. Periodic reads only run for the visible page.
async fn controls(
    weak: slint::Weak<AppWindow>,
    mut pages: watch::Receiver<i32>,
    mut rx: mpsc::Receiver<Control>,
) {
    loop {
        let page = *pages.borrow();
        let mut error = None;
        tokio::select! {
            res=pages.changed()=>{if res.is_err(){break}},
            cmd=rx.recv()=>match cmd{
                None=>break,
                Some(Control::Mix(i,n,v))=>error=audio::mix(&Linux,i,&n,v).await.err(),
                Some(Control::Preset(i))=>error=audio::preset(&Linux,i).await.err(),
                Some(Control::Audio(mic,action))=>error=audio::change(&Linux,mic,action).await.err(),
                Some(Control::Player(id,verb))=>error=media::control(&Linux,&id,verb).await.err(),
            },
            _=tokio::time::sleep(Duration::from_secs(2)), if matches!(page,1|6)=>{}
        }
        let current = *pages.borrow_and_update();
        refresh(&weak, current, error).await;
    }
}

async fn refresh(weak: &slint::Weak<AppWindow>, page: i32, error: Option<String>) {
    if page == 1 {
        let result = audio::read(&Linux).await;
        let streams = audio::list(&Linux).await;
        let _ = weak.upgrade_in_event_loop(move |app| {
            if app.get_active_page() != 1 {
                return;
            }
            let live = app.global::<Live>();
            live.set_mixer(
                match &streams {
                    Err(e) => e.clone(),
                    Ok(v) if v.is_empty() => "Нет активных потоков".into(),
                    _ => String::new(),
                }
                .into(),
            );
            let rows = streams
                .unwrap_or_default()
                .into_iter()
                .map(|(id, name, volume, muted)| Stream {
                    id,
                    name: name.into(),
                    volume,
                    muted,
                })
                .collect::<Vec<_>>();
            live.set_streams(Rc::new(VecModel::from(rows)).into());
            let mut state = String::new();
            let [out, mic] = result.unwrap_or_else(|e| {
                state = e;
                Default::default()
            });
            if state.is_empty() && (out.level.is_none() || mic.level.is_none()) {
                state = "Для части каналов громкость недоступна".into()
            }
            live.set_output(channel(out));
            live.set_input(channel(mic));
            live.set_audio_state(error.unwrap_or(state).into());
        });
    } else if page == 6 {
        let result = media::read(&Linux).await;
        let _ = weak.upgrade_in_event_loop(move |app| {
            if app.get_active_page() != 6 {
                return;
            }
            let live = app.global::<Live>();
            let mut state = String::new();
            let t = result.unwrap_or_else(|e| {
                state = e;
                None
            });
            live.set_instance(t.as_ref().map_or("", |v| &v.player).into());
            live.set_player(t.as_ref().map_or("", |v| &v.name).into());
            live.set_playback(t.as_ref().map_or("", |v| &v.status).into());
            live.set_title(t.as_ref().map_or("", |v| &v.title).into());
            live.set_artist(t.as_ref().map_or("", |v| &v.artist).into());
            live.set_media_state(error.unwrap_or(state).into());
        });
    }
}

pub(super) fn connect(
    app: &AppWindow,
    rt: &Handle,
    notify: Arc<Notify>,
    config: Arc<Mutex<AppConfig>>,
) -> tools::Shutdown {
    let live = app.global::<Live>();
    let (tx, rx) = mpsc::channel(12);
    let (pages, current) = watch::channel(0);
    let (vu_tx, mut vu_rx) = watch::channel((0i32, false));
    let vu_page_tx = vu_tx.clone();
    live.on_page(move |page| {
        pages.send_replace(page);
        vu_page_tx.send_modify(|s| s.0 = page);
    });
    let weak_vu_mode = app.as_weak();
    live.on_set_audio_mode(move |mic| {
        if let Some(app) = weak_vu_mode.upgrade() {
            app.global::<Live>().set_audio_mic_mode(mic);
        }
        vu_tx.send_modify(|s| s.1 = mic);
    });
    rt.spawn(controls(app.as_weak(), current, rx));

    // Real PipeWire / PulseAudio stereo level meter — runs ONLY while AudioPage (page 1) is open
    let weak_vu = app.as_weak();
    rt.spawn(async move {
        let mut active_task: Option<(watch::Sender<bool>, tokio::task::JoinHandle<()>)> = None;
        loop {
            let (page, mic) = *vu_rx.borrow_and_update();
            if let Some((stop_tx, handle)) = active_task.take() {
                let _ = stop_tx.send(true);
                handle.abort();
            }
            if page == 1 {
                let (stop_tx, stop_rx) = watch::channel(false);
                let w = weak_vu.clone();
                let handle = tokio::spawn(async move {
                    audio::stream_levels(
                        mic,
                        move |l, r, dl, dr, live_ok| {
                            let _ = w.upgrade_in_event_loop(move |a| {
                                let g = a.global::<Live>();
                                g.set_vu_left(l);
                                g.set_vu_right(r);
                                g.set_vu_db_left(dl.into());
                                g.set_vu_db_right(dr.into());
                                g.set_vu_active(live_ok);
                            });
                        },
                        stop_rx,
                    )
                    .await;
                });
                active_task = Some((stop_tx, handle));
            } else {
                let _ = weak_vu.upgrade_in_event_loop(|a| {
                    let g = a.global::<Live>();
                    g.set_vu_left(0.0);
                    g.set_vu_right(0.0);
                    g.set_vu_db_left("−∞ dB".into());
                    g.set_vu_db_right("−∞ dB".into());
                    g.set_vu_active(false);
                });
            }
            if vu_rx.changed().await.is_err() {
                break;
            }
        }
        if let Some((stop_tx, handle)) = active_task.take() {
            let _ = stop_tx.send(true);
            handle.abort();
        }
    });

    // Real native text/log file attachment picker for NEXUS Интеллект
    let weak_att = app.as_weak();
    let rt_att = rt.clone();
    live.on_attach_file(move || {
        let w = weak_att.clone();
        rt_att.spawn(async move {
            match crate::converter::picker().await {
                Ok(path_str) => {
                    let path = std::path::PathBuf::from(&path_str);
                    let name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("файл")
                        .to_string();
                    let read_res = tokio::task::spawn_blocking(move || read_text_attachment(&path))
                        .await
                        .unwrap_or_else(|_| Err("Не удалось прочитать файл".to_string()));
                    let _ = w.upgrade_in_event_loop(move |a| {
                        let g = a.global::<Live>();
                        match read_res {
                            Ok(content) => {
                                g.set_attachment_name(name.into());
                                g.set_attachment_text(content.into());
                                g.set_chat_state("Файл прикреплён к следующему запросу".into());
                            }
                            Err(err) => g.set_chat_state(err.into()),
                        }
                    });
                }
                Err(err) => {
                    let _ = w.upgrade_in_event_loop(move |a| {
                        a.global::<Live>().set_chat_state(err.into());
                    });
                }
            }
        });
    });

    let weak_clr = app.as_weak();
    live.on_clear_attachment(move || {
        if let Some(app) = weak_clr.upgrade() {
            let g = app.global::<Live>();
            g.set_attachment_name("".into());
            g.set_attachment_text("".into());
            g.set_chat_state("".into());
        }
    });

    // Honest local voice STT capability check
    let weak_voice = app.as_weak();
    let rt_voice = rt.clone();
    live.on_voice_input(move || {
        let w = weak_voice.clone();
        rt_voice.spawn(async move {
            let status = detect_voice_stt_status().await;
            let _ = w.upgrade_in_event_loop(move |a| {
                a.global::<Live>().set_chat_state(status.into());
            });
        });
    });
    let weak = app.as_weak();
    let shutdown = tools::wire(app, rt, config.clone());
    let mix = tx.clone();
    live.on_mix(move |i, n, v| {
        let _ = mix.try_send(Control::Mix(i, n.into(), v));
    });
    let presets = tx.clone();
    live.on_preset(move |i| {
        let _ = presets.try_send(Control::Preset(i));
    });
    let player_tx = tx.clone();
    live.on_media(move |id| {
        if let Some(app) = weak.upgrade() {
            let live = app.global::<Live>();
            if player_tx
                .try_send(Control::Player(live.get_instance().into(), id))
                .is_err()
            {
                live.set_media_state("Плеер занят".into())
            }
        }
    });
    let weak = app.as_weak();
    live.on_audio(move |mic, kind, value| {
        if let Some(app) = weak.upgrade() {
            let live = app.global::<Live>();
            let action = match kind {
                0 => Change::Volume(value),
                1 => Change::Mute,
                _ => {
                    let c = if mic {
                        live.get_input()
                    } else {
                        live.get_output()
                    };
                    let i = value as usize;
                    let (Some(id), Some(name)) = (c.ids.row_data(i), c.devices.row_data(i)) else {
                        return;
                    };
                    Change::Default(id as u32, name.into())
                }
            };
            if tx.try_send(Control::Audio(mic, action)).is_err() {
                live.set_audio_state("Аудиосервис занят".into())
            }
        }
    });
    let weak = app.as_weak();
    let runtime = rt.clone();
    live.on_action(move |id| {
        let Some(app) = weak.upgrade() else { return };
        let live = app.global::<Live>();
        if live.get_action_busy() {
            return;
        }
        live.set_action_busy(true);
        live.set_action_state("Выполняется…".into());
        let weak = weak.clone();
        runtime.spawn(async move {
            let text = actions::execute(&Linux, id).await.unwrap_or_else(|e| e);
            let _ = weak.upgrade_in_event_loop(move |app| {
                app.global::<Live>().set_action_busy(false);
                app.global::<Live>().set_action_state(text.into());
            });
        });
    });
    chat(app, rt.clone(), notify, config);
    shutdown
}

fn live_telemetry_context(app: &AppWindow) -> String {
    let mut lines = vec![format!("ОС и ядро: {}", app.get_os_kernel_text())];
    if !app.get_monitoring_active() {
        lines.push("Телеметрия: мониторинг поставлен на паузу.".into());
        return lines.join("\n");
    }
    lines.push(format!(
        "ЦП ({}): загрузка {}, температура {}, частота {}",
        app.get_cpu_model(),
        app.get_cpu_usage_text(),
        app.get_cpu_temp_text(),
        app.get_cpu_freq_text()
    ));
    lines.push(format!(
        "ГП ({}): загрузка {}, температура {}, VRAM {}",
        app.get_gpu_name(),
        app.get_gpu_usage_text(),
        app.get_gpu_temp_text(),
        app.get_gpu_vram_text()
    ));
    lines.push(format!(
        "ОЗУ: {} ({}, всего {})",
        app.get_ram_usage_text(),
        app.get_ram_detail_text(),
        app.get_ram_total_text()
    ));
    lines.push(format!(
        "Накопитель: {} ({})",
        app.get_disk_usage_text(),
        app.get_disk_detail_text()
    ));
    let top_procs = app
        .get_processes()
        .iter()
        .take(3)
        .map(|p| format!("{} (ЦП {}, ОЗУ {})", p.name, p.cpu_text, p.rss_text))
        .collect::<Vec<_>>();
    if !top_procs.is_empty() {
        lines.push(format!("Топ-3 процесса: {}", top_procs.join("; ")));
    }
    lines.join("\n")
}

fn summary(app: &AppWindow, processes: bool) -> String {
    if !app.get_monitoring_active() {
        return "Мониторинг на паузе.".into();
    }
    let mut text = format!(
        "ЦП {} · ГП {} · ОЗУ {} · Диск {}. Температура ГП: {}.",
        app.get_cpu_usage_text(),
        app.get_gpu_usage_text(),
        app.get_ram_usage_text(),
        app.get_disk_usage_text(),
        app.get_gpu_temp_text()
    );
    let output = app.global::<Live>().get_output();
    if output.volume >= 0 {
        text += &format!(
            " Последний замер звука: {}%{}.",
            output.volume,
            if output.muted {
                " (выключен)"
            } else {
                ""
            }
        );
    }
    if processes {
        let rows = app
            .get_processes()
            .iter()
            .take(5)
            .map(|p| format!("{} · ЦП {} · {}", p.name, p.cpu_text, p.rss_text))
            .collect::<Vec<_>>();
        if !rows.is_empty() {
            text += &format!("\nПроцессы:\n{}", rows.join("\n"));
        }
    }
    text
}
fn diagnostic(app: &AppWindow, id: i32) -> (&'static str, String) {
    match id {
        0 => ("Что нагружает ПК?", summary(app, true)),
        1 => (
            "Температура ГП",
            if !app.get_monitoring_active() || app.get_gpu_temp_text() == "—" {
                "Нет свежих данных датчика ГП.".into()
            } else {
                format!("{} · {}", app.get_gpu_name(), app.get_gpu_temp_text())
            },
        ),
        2 => (
            "Перед игрой",
            format!(
                "{}\nПроверьте фоновые процессы и закройте ненужные приложения. Настройки не изменены.",
                summary(app, false)
            ),
        ),
        _ => ("Сводка системы", summary(app, false)),
    }
}
fn chat(app: &AppWindow, rt: Handle, notify: Arc<Notify>, config: Arc<Mutex<AppConfig>>) {
    let weak = app.as_weak();
    let history = Arc::new(Mutex::new(Vec::<Message>::new()));
    let start = move |prompt: Option<String>, diagnosis: Option<i32>| {
        let Some(app) = weak.upgrade() else { return };
        let live = app.global::<Live>();
        if live.get_busy() {
            return;
        }
        if live.get_messages().row_count() == 0 {
            history.lock().unwrap().clear();
        }
        let options = config.lock().unwrap().options.clone();
        let local = diagnosis.map(|i| diagnostic(&app, i));
        let prompt = local
            .as_ref()
            .map(|(label, _)| label.to_string())
            .or(prompt);
        let pull = prompt.is_none();
        let system = if !pull && local.is_none() {
            Some(Message {
                role: "system".into(),
                content: intelligence::system_prompt(&live_telemetry_context(&app)),
            })
        } else {
            None
        };
        let request = if let Some(raw_content) = prompt {
            let model = live.get_model_name();
            let att_name = live.get_attachment_name().to_string();
            let att_text = live.get_attachment_text().to_string();
            if local.is_none() && raw_content.trim().is_empty() && att_text.is_empty() {
                return;
            }
            if local.is_none() {
                if options.cloud && !live.get_cloud_ready() {
                    live.set_chat_state(
                        "Укажите API-ключ и модель в разделе «Модель» (BYOK)".into(),
                    );
                    return;
                }
                if !options.cloud && model.is_empty() {
                    live.set_chat_state(
                        "Нет активной локальной модели Ollama — откройте «Модель»".into(),
                    );
                    return;
                }
            }
            let (display_body, model_content) = if local.is_none() && !att_text.is_empty() {
                live.set_attachment_name("".into());
                live.set_attachment_text("".into());
                let user_q = if raw_content.trim().is_empty() {
                    format!("Проанализируй прикреплённый файл {att_name}.")
                } else {
                    raw_content.clone()
                };
                let display = format!("[Файл: {att_name}]\n{user_q}");
                let full = format!("[Содержимое файла {att_name}]\n{att_text}\n\n{user_q}");
                (display, full)
            } else {
                (raw_content.clone(), raw_content)
            };
            let mut entries = live.get_messages().iter().collect::<Vec<_>>();
            entries.push(Entry {
                user: true,
                body: display_body.into(),
            });
            entries.push(Entry::default());
            live.set_messages(Rc::new(VecModel::from(entries)).into());
            let mut messages = history.lock().unwrap().clone();
            messages.push(Message {
                role: "user".into(),
                content: model_content,
            });
            Request::Chat(model.into(), messages)
        } else if live.get_no_models() && !options.cloud {
            Request::Pull
        } else {
            return;
        };
        live.set_busy(true);
        live.set_pulling(pull);
        live.set_progress(0.);
        let config = config.clone();
        live.set_chat_state(
            if pull {
                "Загрузка Qwen…"
            } else {
                "NEXUS отвечает…"
            }
            .into(),
        );
        let weak = weak.clone();
        let notify = notify.clone();
        let history = history.clone();
        rt.spawn(async move {
            let mut raw_answer = String::new();
            let mut last_rendered = String::new();
            let mut context = match &request {
                Request::Chat(_, messages) => messages.clone(),
                _ => vec![],
            };
            let weak_set = weak.clone();
            let set_bubble = move |body: String| {
                let _ = weak_set.upgrade_in_event_loop(move |app| {
                    let messages = app.global::<Live>().get_messages();
                    let count = messages.row_count();
                    if count > 0
                        && let Some(mut entry) = messages.row_data(count - 1)
                    {
                        entry.body = body.into();
                        messages.set_row_data(count - 1, entry);
                    }
                });
            };
            let mut emit = |token: String, progress: Option<f32>| {
                if pull {
                    let _ = weak.upgrade_in_event_loop(move |app| {
                        let live = app.global::<Live>();
                        if let Some(progress) = progress {
                            live.set_progress(progress);
                        }
                        live.set_chat_state(token.into());
                    });
                    return;
                }
                raw_answer.push_str(&token);
                let clean = intelligence::sanitize_ai_stream(&raw_answer);
                if clean != last_rendered {
                    last_rendered = clean.clone();
                    set_bubble(clean);
                }
            };
            let is_local = local.is_some();
            let mut result = if is_local || options.cloud {
                let text = match local {
                    Some((_, text)) => Ok(text),
                    None => {
                        let mut api_messages = context.clone();
                        if let Some(msg) = system {
                            api_messages.insert(0, msg);
                        }
                        intelligence::byok::complete(&options, &api_messages)
                            .await
                            .map(|t| intelligence::sanitize_ai_response(&t))
                    }
                };
                match text {
                    Ok(text) => {
                        let mut shown = String::new();
                        intelligence::typewriter(
                            &text,
                            || config.lock().unwrap().reduced_motion,
                            |token| {
                                shown.push_str(&token);
                                raw_answer = shown.clone();
                                last_rendered = shown.clone();
                                set_bubble(shown.clone());
                            },
                        )
                        .await;
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            } else {
                let mut request = request;
                if let (Some(msg), Request::Chat(_, messages)) = (system, &mut request) {
                    messages.insert(0, msg);
                }
                intelligence::stream(request, &mut emit).await
            };
            let final_answer = if is_local {
                raw_answer.trim().to_string()
            } else {
                intelligence::sanitize_ai_response(&raw_answer)
            };
            if result.is_ok() && !pull && !final_answer.is_empty() && final_answer != last_rendered
            {
                set_bubble(final_answer.clone());
            }
            if result.is_ok() && !pull && diagnosis.is_none() {
                if final_answer.is_empty() {
                    result = Err("Модель вернула пустой ответ".into())
                } else {
                    context.push(Message {
                        role: "assistant".into(),
                        content: final_answer,
                    });
                    context.drain(..context.len().saturating_sub(20));
                    *history.lock().unwrap() = context;
                }
            }
            if pull {
                notify.notify_one();
            }
            let _ = weak.upgrade_in_event_loop(move |app| {
                let live = app.global::<Live>();
                live.set_busy(false);
                live.set_pulling(false);
                if let Err(reason) = result {
                    live.set_chat_state(reason.into());
                    if !pull {
                        let messages = live.get_messages();
                        let i = messages.row_count() - 1;
                        if let Some(mut entry) = messages.row_data(i) {
                            entry.body.push_str(" [Ответ прерван]");
                            messages.set_row_data(i, entry);
                        }
                    }
                } else {
                    live.set_chat_state(if pull { "Qwen загружена" } else { "" }.into());
                }
            });
        });
    };
    let send = start.clone();
    app.global::<Live>()
        .on_send(move |s| send(Some(s.into()), None));
    let diagnose = start.clone();
    app.global::<Live>()
        .on_diagnose(move |i| diagnose(None, Some(i)));
    app.global::<Live>().on_pull(move || start(None, None));
}

fn read_text_attachment(path: &std::path::Path) -> std::result::Result<String, String> {
    use std::io::Read;
    const MAX_READ_BYTES: u64 = 65_536;
    const MAX_CHARS: usize = 6_000;

    let file = std::fs::File::open(path).map_err(|e| format!("Не удалось открыть файл: {e}"))?;
    let mut raw = Vec::new();
    file.take(MAX_READ_BYTES)
        .read_to_end(&mut raw)
        .map_err(|e| format!("Ошибка чтения файла: {e}"))?;
    if raw.contains(&0) {
        return Err("Бинарные файлы не поддерживаются — выберите текст или лог".into());
    }
    let text = String::from_utf8(raw)
        .map_err(|_| "Файл не в кодировке UTF-8 — выберите текстовый файл".to_string())?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("Выбранный файл пуст".into());
    }
    let mut out: String = trimmed.chars().take(MAX_CHARS).collect();
    if trimmed.chars().count() > MAX_CHARS {
        out.push_str("\n…[содержимое обрезано до 6000 символов]");
    }
    Ok(out)
}

async fn detect_voice_stt_status() -> String {
    use crate::actions::Runner;
    let has_whisper = Linux.run("whisper-cli", &["--help"]).await.is_ok();
    if !has_whisper {
        return "Голосовой ввод недоступен: установите локальный движок whisper-cli".into();
    }
    let env_model = std::env::var("WHISPER_MODEL")
        .ok()
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_file());
    let home_model = std::env::var_os("HOME")
        .map(|h| std::path::PathBuf::from(h).join(".local/share/whisper"))
        .and_then(|dir| std::fs::read_dir(dir).ok())
        .and_then(|entries| {
            entries
                .flatten()
                .map(|e| e.path())
                .find(|p| p.extension().and_then(|e| e.to_str()) == Some("bin"))
        });
    if env_model.or(home_model).is_some() {
        "whisper-cli готов · используйте системную диктовку или текстовый ввод".into()
    } else {
        "Голосовой ввод: whisper-cli найден, но модель .bin не задана (~/.local/share/whisper)"
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use i_slint_backend_testing::{TestingBackend, TestingBackendOptions};

    #[test]
    fn attachment_reader_truncates_and_rejects_binary() {
        let dir = tempfile::tempdir().unwrap();
        let bin_path = dir.path().join("bin.dat");
        std::fs::write(&bin_path, [0u8, 1, 2, 3]).unwrap();
        assert!(read_text_attachment(&bin_path).is_err());

        let txt_path = dir.path().join("log.txt");
        std::fs::write(&txt_path, "a".repeat(7500)).unwrap();
        let out = read_text_attachment(&txt_path).unwrap();
        assert!(out.contains("обрезано до 6000 символов"));
    }

    #[test]
    fn render_pages_without_services() {
        slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
            mock_time: true,
            threading: false,
            renderer_name: Some("software".into()),
        })))
        .unwrap();
        let app = AppWindow::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nexus-rs/settings.json");
        let target = path.clone();
        profiles(
            &app,
            Arc::new(Mutex::new(AppConfig::default())),
            move |cfg| cfg.save_to(&target),
        );
        app.invoke_select_profile("Игровой".into());
        assert!(app.global::<Live>().get_quiet());
        assert!(app.global::<Theme>().get_reduced_motion());
        assert_eq!(AppConfig::load_from(&path).active_profile, "Игровой");
        app.global::<Live>().invoke_create(Preset {
            name: "Тест".into(),
            ..Default::default()
        });
        assert_eq!(app.get_active_profile(), "Тест");
        assert_eq!(AppConfig::load_from(&path).custom_profiles.len(), 1);
        app.global::<Live>().invoke_remove("Тест".into());
        assert_eq!(AppConfig::load_from(&path), AppConfig::default());
        assert_eq!(app.get_active_profile(), "Рабочий");
        assert!(!app.global::<Live>().get_quiet());
        app.global::<Theme>().set_reduced_motion(true);
        let live = app.global::<Live>();
        assert_eq!(live.get_input().volume, -1);
        assert_eq!(live.get_output().volume, -1);
        live.set_output(channel(audio::Channel {
            devices: vec![(12, "Тестовый выход".into())],
            selected: Some(0),
            level: Some((64, false)),
        }));
        live.set_streams(
            Rc::new(VecModel::from(vec![
                Stream {
                    id: 32,
                    name: "Плеер".into(),
                    volume: 45,
                    muted: false,
                },
                Stream {
                    id: 37,
                    name: "Браузер".into(),
                    volume: 75,
                    muted: true,
                },
            ]))
            .into(),
        );
        live.set_messages(
            Rc::new(VecModel::from(vec![
                Entry {
                    user: true,
                    body: "Как сменить профиль?".into(),
                },
                Entry {
                    user: false,
                    body: "Откройте раздел «Профили» и выберите подходящий режим. "
                        .repeat(5)
                        .into(),
                },
            ]))
            .into(),
        );
        app.set_cpu_model("AMD Ryzen 7 9800X3D".into());
        app.set_cpu_meta_text("8 ядер / 16 потоков · 5.20 ГГц".into());
        app.set_cpu_freq_text("5.20 ГГц".into());
        app.set_cpu_usage(24.0);
        app.set_cpu_usage_text("24%".into());
        app.set_cpu_temp_text("48 °C".into());
        app.set_gpu_available(true);
        app.set_gpu_name("NVIDIA GeForce RTX 5070 Ti".into());
        app.set_gpu_usage(37.0);
        app.set_gpu_usage_text("37%".into());
        app.set_gpu_vram_text("4.2 / 16 ГБ".into());
        app.set_gpu_temp_text("52 °C".into());
        app.set_gpu_power_text("72 / 300 Вт".into());
        app.set_ram_usage(58.0);
        app.set_ram_usage_text("58%".into());
        app.set_ram_total_text("32 ГБ Установлено".into());
        app.set_ram_detail_text("Используется: 18.6 ГБ • Доступно: 13.4 ГБ".into());
        app.set_swap_detail_text("Swap: 0.4 ГБ / 8.0 ГБ".into());
        app.set_disk_usage(45.0);
        app.set_disk_usage_text("45%".into());
        app.set_disk_detail_text("450.0 ГБ / 1000.0 ГБ".into());
        app.set_os_kernel_text("CachyOS · Linux 6.13.4".into());
        app.set_self_rss_text("68.4 MiB".into());
        app.set_uptime_text("04:12:45".into());
        app.set_date_time_text("Вс, 20 декабря 2026 • 23:10".into());
        let mut ring = HistoryRing::new(60);
        for i in 0..60 {
            let t = i as f32 / 9.0;
            ring.push(crate::telemetry::plot::HistorySample {
                cpu: Some((42.0 + 26.0 * (t * 0.85).sin() + 10.0 * (t * 1.7).cos()).clamp(8.0, 92.0)),
                gpu: Some((45.0 + 22.0 * (t * 0.65 + 1.2).sin() + 8.0 * (t * 1.3).cos()).clamp(10.0, 90.0)),
                ram: Some((40.0 + 14.0 * (t * 0.5 + 2.4).sin()).clamp(18.0, 72.0)),
            });
        }
        app.set_history_image(Image::from_rgba8(
            crate::telemetry::plot::render_history_plot_with_palette(
                &ring,
                720,
                240,
                true,
                plot_palette_from_window(&app),
            ),
        ));
        app.set_cpu_cores(
            Rc::new(VecModel::from(
                (0..16)
                    .map(|i| CoreReading {
                        label: format!("C{i}").into(),
                        usage: 18.0 + ((i * 23) % 62) as f32,
                        usage_text: format!("{}%", 18 + (i * 23) % 62).into(),
                    })
                    .collect::<Vec<_>>(),
            ))
            .into(),
        );
        app.set_storage_items(
            Rc::new(VecModel::from(vec![StorageItem {
                mount: "/".into(),
                device: "/dev/nvme0n1p2".into(),
                fs_type: "NVMe SSD · btrfs".into(),
                usage: 45.0,
                usage_text: "45%".into(),
                capacity_text: "450.0 ГБ / 1000.0 ГБ".into(),
            }]))
            .into(),
        );
        app.set_processes(
            Rc::new(VecModel::from(vec![
                ProcessRow {
                    pid: "1420".into(),
                    name: "firefox".into(),
                    cpu_usage: 4.8,
                    cpu_text: "4.8%".into(),
                    rss_text: "642 MiB".into(),
                },
                ProcessRow {
                    pid: "2088".into(),
                    name: "nexus-desktop-rs".into(),
                    cpu_usage: 2.1,
                    cpu_text: "2.1%".into(),
                    rss_text: "68 MiB".into(),
                },
                ProcessRow {
                    pid: "3104".into(),
                    name: "Hyprland".into(),
                    cpu_usage: 1.4,
                    cpu_text: "1.4%".into(),
                    rss_text: "88 MiB".into(),
                },
                ProcessRow {
                    pid: "4122".into(),
                    name: "pipewire".into(),
                    cpu_usage: 0.3,
                    cpu_text: "0.3%".into(),
                    rss_text: "24 MiB".into(),
                },
            ]))
            .into(),
        );
        live.set_tools_status("yt-dlp · FFmpeg готовы".into());
        live.set_otp_dbus(true);
        live.set_otp_code("482910".into());
        live.set_otp_source("Уведомление · Telegram".into());
        live.set_clean(true);
        live.set_layout(true);
        live.set_rules("kitty=0,code=0,telegram=1".into());
        live.set_has_picked_color(true);
        live.set_picked_hex("#00E5FF".into());
        live.set_picked_color(slint::Color::from_rgb_u8(0, 229, 255));
        app.show().unwrap();
        for (width, height) in [(960, 640), (1280, 720), (1920, 1080)] {
            app.window()
                .set_size(slint::PhysicalSize::new(width, height));
            let mut prev = None;
            for (n, page) in [0, 1, 2, 3, 3, 3, 4, 5, 6, 7].into_iter().enumerate() {
                live.set_cloud(n == 4);
                live.set_setup(n == 4);
                live.set_pulling(n == 5);
                live.set_progress(0.42);
                live.set_endpoint("https://example.invalid/v1".into());
                app.set_active_page(page);
                let frame = app.window().take_snapshot().unwrap();
                assert_eq!((frame.width(), frame.height()), (width, height));
                assert_ne!(prev.as_deref(), Some(frame.as_bytes()));
                prev = Some(frame.as_bytes().to_vec());
            }
        }
        // Drive real pointer events with a recorder in place of PipeWire.
        use slint::platform::{PointerEventButton, WindowEvent};
        let calls = Rc::new(RefCell::new(Vec::new()));
        let captured = calls.clone();
        live.on_audio(move |mic, kind, value| captured.borrow_mut().push((mic, kind, value)));
        app.window().set_size(slint::PhysicalSize::new(1280, 720));
        app.set_active_page(1);
        app.window().take_snapshot().unwrap();
        let click = |x, y| {
            let position = slint::LogicalPosition::new(x, y);
            let button = PointerEventButton::Left;
            app.window()
                .dispatch_event(WindowEvent::PointerMoved { position });
            app.window()
                .dispatch_event(WindowEvent::PointerPressed { position, button });
            app.window()
                .dispatch_event(WindowEvent::PointerReleased { position, button });
        };
        // Click gain slider and mute button in the "Уровень сигнала" card (at 1280x720)
        click(685., 370.);
        click(635., 666.);
        assert!(
            matches!(
                calls.borrow().as_slice(),
                [(false, 0, 15..=80), (false, 1, 0)]
            ),
            "{calls:?}"
        );
        let opts_path = path.clone();
        preferences::wire(&app, Arc::new(Mutex::new(AppConfig::default())), move |c| {
            c.save_to(&opts_path)
        });
        app.set_active_page(7);
        app.window().take_snapshot().unwrap();
        // Click visual theme thumbnail #1 ("Violet") at 1280x720
        click(440., 300.);
        assert_eq!(app.global::<Theme>().get_preset(), 1);
        assert_eq!(AppConfig::load_from(&path).options.theme, 1);
        live.invoke_credentials(
            "https://example.invalid/v1".into(),
            "dummy".into(),
            "mock".into(),
        );
        assert!(live.get_cloud_ready());
        live.set_cloud(true);
        live.invoke_save();
        assert_eq!(live.get_messages().row_count(), 0);
        assert!(AppConfig::load_from(&path).options.cloud);
        live.invoke_forget();
        assert!(!live.get_cloud());
        assert!(AppConfig::load_from(&path).options.key.is_empty());
        app.hide().unwrap();
    }
}
