//! Assistant conversation: local Ollama, the user's own cloud key, and answers from sensors.
use super::*;
use crate::{
    config::Options,
    intelligence::{self, Message, Request, byok},
};
use slint::Model;
use tokio::runtime::Handle;

const HISTORY: usize = 20;

pub(super) fn show_models(app: &AppWindow, status: &OllamaStatus) {
    let l = app.global::<Live>();
    let names: Vec<slint::SharedString> = status
        .models
        .iter()
        .filter(|m| intelligence::local(m))
        .map(Into::into)
        .collect();
    l.set_ollama(status.available);
    l.set_ollama_text(
        if status.available && names.is_empty() {
            crate::tr!("{}, моделей пока нет", status.short_label())
        } else {
            status.short_label()
        }
        .into(),
    );
    l.set_has_qwen(status.models.iter().any(|m| m == intelligence::PULL_MODEL));
    // The saved choice wins while it is installed, then the best guess.
    let current = l.get_model_name();
    let index = names.iter().position(|m| *m == current).or_else(|| {
        let best = status.selected()?;
        names.iter().position(|m| m == best)
    });
    l.set_model_name(index.map(|i| names[i].clone()).unwrap_or(current));
    update_rows(l.get_models(), names, |m| l.set_models(m));
    l.set_model_index(index.map_or(-1, |i| i as i32));
}

/// What the assistant is told about the computer. Nothing unless the user allowed it.
fn sensor_context(app: &AppWindow, options: &Options) -> String {
    let l = app.global::<Live>();
    if !options.context {
        return crate::lang::t("не переданы: пользователь не включил передачу показаний.").into();
    }
    if l.get_paused() {
        return crate::lang::t("мониторинг на паузе.").into();
    }
    let t = app.global::<Telemetry>();
    let mut text = crate::tr!("Система: {}\n{}", t.get_os(), readings(app));
    if options.processes {
        text += &top_processes(&t);
    }
    text
}

fn readings(app: &AppWindow) -> String {
    let t = app.global::<Telemetry>();
    let percent = |v: f32| {
        if v < 0.0 {
            crate::lang::t("нет данных").to_string()
        } else {
            format!("{v:.0}%")
        }
    };
    let mut lines = vec![crate::tr!(
        "Процессор {}: {}, {}, {}",
        t.get_cpu_model(),
        percent(t.get_cpu()),
        t.get_cpu_temp(),
        t.get_cpu_freq()
    )];
    if t.get_has_gpu() {
        lines.push(crate::tr!(
            "Видеокарта {}: {}, {}, видеопамять {}",
            t.get_gpu_name(),
            percent(t.get_gpu()),
            t.get_gpu_temp(),
            t.get_vram_text()
        ));
    }
    lines.push(crate::tr!(
        "Память: {}, занято {}",
        percent(t.get_ram()),
        t.get_ram_text()
    ));
    lines.push(crate::tr!(
        "Системный диск: {}, занято {}",
        percent(t.get_disk()),
        t.get_disk_text()
    ));
    lines.join("\n")
}

fn top_processes(t: &Telemetry) -> String {
    let rows: Vec<_> = t
        .get_processes()
        .iter()
        .take(5)
        .map(|p| crate::tr!("{}: ЦП {}, память {}", p.name, p.cpu, p.memory))
        .collect();
    if rows.is_empty() {
        String::new()
    } else {
        crate::tr!("\nСамые активные процессы:\n{}", rows.join("\n"))
    }
}

/// Answers from sensors alone; no model is involved.
fn diagnosis(app: &AppWindow, id: i32) -> (&'static str, String) {
    let t = app.global::<Telemetry>();
    let title = match id {
        0 => crate::lang::t("Что нагружает ПК?"),
        1 => crate::lang::t("Температуры"),
        _ => crate::lang::t("Сводка"),
    };
    if app.global::<Live>().get_paused() || !t.get_ready() {
        return (
            title,
            crate::lang::t("Датчики сейчас не опрашиваются.").into(),
        );
    }
    let body = match id {
        0 => top_processes(&t).trim_start().to_string(),
        1 => crate::tr!(
            "Процессор: {}\nВидеокарта: {}",
            t.get_cpu_temp(),
            t.get_gpu_temp()
        ),
        _ => readings(app),
    };
    if body.is_empty() {
        return (
            title,
            crate::lang::t("Список процессов ещё собирается, повторите через секунду.").into(),
        );
    }
    (title, body)
}

pub(super) fn push(app: &AppWindow, user: bool, body: &str) {
    reveal::finish(app);
    let l = app.global::<Live>();
    let entry = Entry {
        user,
        body: body.into(),
        state: if user { reveal::DONE } else { reveal::WAITS },
        ..Default::default()
    };
    let list = l.get_messages();
    if let Some(rows) = list.as_any().downcast_ref::<VecModel<Entry>>() {
        rows.push(entry);
    } else {
        l.set_messages(model([entry]));
    }
}

pub(super) fn wire(
    app: &AppWindow,
    rt: &Handle,
    refresh: Arc<Notify>,
    config: Arc<Mutex<AppConfig>>,
) {
    let l = app.global::<Live>();
    l.set_model_name(config.lock().unwrap().options.local_model.clone().into());
    let history = Arc::new(Mutex::new(Vec::<Message>::new()));
    let stop = Arc::new(Notify::new());

    let notify = refresh.clone();
    l.on_refresh_models(move || notify.notify_one());
    let signal = stop.clone();
    l.on_stop(move || signal.notify_waiters());

    let (weak, log) = (app.as_weak(), history.clone());
    l.on_clear_chat(move || {
        log.lock().unwrap().clear();
        if let Some(app) = weak.upgrade() {
            let l = app.global::<Live>();
            reveal::forget();
            l.set_messages(ModelRc::default());
            l.set_chat_state("".into());
        }
    });

    let weak = app.as_weak();
    l.on_diagnose(move |id| {
        if let Some(app) = weak.upgrade() {
            let (question, answer) = diagnosis(&app, id);
            push(&app, true, question);
            push(&app, false, "");
            reveal::write(&app, answer, Some(reveal::DONE));
        }
    });

    let (weak, runtime, signal) = (app.as_weak(), rt.clone(), stop.clone());
    l.on_send(move |text| {
        let Some(app) = weak.upgrade() else { return };
        let l = app.global::<Live>();
        let options = config.lock().unwrap().options.clone();
        let file = l.get_attachment_name();
        if l.get_busy() || (text.trim().is_empty() && file.is_empty()) {
            return;
        }
        let model_name = l.get_model_name();
        if options.cloud && !l.get_cloud_ready() {
            return l.set_chat_state(
                crate::lang::t("Укажите модель и ключ на вкладке «Облако»").into(),
            );
        }
        if !options.cloud && (!l.get_ollama() || l.get_model_index() < 0) {
            return l.set_chat_state(
                crate::lang::t("Нет локальной модели: запустите Ollama и скачайте Qwen").into(),
            );
        }
        let (shown, full) = if file.is_empty() {
            (text.to_string(), text.to_string())
        } else {
            let question = if text.trim().is_empty() {
                crate::lang::t("Разбери этот файл.")
            } else {
                text.as_str()
            };
            (
                crate::tr!("{}\n\nФайл: {}", question, file),
                crate::tr!(
                    "Содержимое файла {}:\n{}\n\n{}",
                    file,
                    l.get_attachment_text(),
                    question
                ),
            )
        };
        l.invoke_clear_attachment();
        push(&app, true, &shown);
        push(&app, false, "");
        l.set_busy(true);
        l.set_chat_state("".into());

        let mut messages = vec![Message {
            role: "system".into(),
            content: intelligence::system_prompt(&sensor_context(&app, &options)),
        }];
        let question = Message {
            role: "user".into(),
            content: full,
        };
        messages.extend(history.lock().unwrap().iter().cloned());
        messages.push(question.clone());

        let (weak, history, stop) = (weak.clone(), history.clone(), signal.clone());
        runtime.spawn(async move {
            let mut raw = String::new();
            let work = async {
                if options.cloud {
                    raw = byok::complete(&options, &messages).await?;
                    return Ok(());
                }
                let mut shown = String::new();
                intelligence::stream(Request::Chat(model_name.into(), messages), |token, _| {
                    raw.push_str(&token);
                    let clean = intelligence::sanitize_ai_stream(&raw);
                    if clean != shown {
                        shown = clean.clone();
                        let _ = weak.upgrade_in_event_loop(move |a| reveal::write(&a, clean, None));
                    }
                })
                .await
            };
            let result = tokio::select! {
                result = work => result,
                _ = stop.notified() => Err(String::new()),
            };
            let answer = intelligence::sanitize_ai_response(&raw);
            let partial = answer.clone();
            let result = result.and_then(|()| {
                if answer.is_empty() {
                    Err(crate::lang::t("Модель вернула пустой ответ").into())
                } else {
                    Ok(answer.clone())
                }
            });
            if result.is_ok() {
                let mut log = history.lock().unwrap();
                log.push(question);
                log.push(Message {
                    role: "assistant".into(),
                    content: answer,
                });
                let extra = log.len().saturating_sub(HISTORY);
                log.drain(..extra);
            }
            let _ = weak.upgrade_in_event_loop(move |app| {
                let l = app.global::<Live>();
                l.set_busy(false);
                match result {
                    Ok(answer) => reveal::write(&app, answer, Some(reveal::DONE)),
                    // Stopped by the user: nothing went wrong.
                    Err(e) if e.is_empty() => {
                        reveal::write(&app, partial, Some(reveal::STOPPED));
                    }
                    Err(e) => {
                        l.set_chat_state(e.into());
                        reveal::write(&app, partial, Some(reveal::FAILED));
                    }
                }
            });
        });
    });

    let (weak, runtime) = (app.as_weak(), rt.clone());
    l.on_pull(move || {
        let Some(app) = weak.upgrade() else { return };
        let l = app.global::<Live>();
        if l.get_busy() {
            return;
        }
        l.set_busy(true);
        l.set_pulling(true);
        l.set_progress(0.0);
        let (weak, stop, refresh) = (weak.clone(), stop.clone(), refresh.clone());
        runtime.spawn(async move {
            let work = intelligence::stream(Request::Pull, |_, progress| {
                if let Some(p) = progress {
                    let _ = weak.upgrade_in_event_loop(move |a| a.global::<Live>().set_progress(p));
                }
            });
            let result = tokio::select! {
                result = work => result,
                _ = stop.notified() => {
                    Err(crate::lang::t("Загрузка остановлена, скачанная часть сохранится").to_string())
                }
            };
            refresh.notify_one();
            let _ = weak.upgrade_in_event_loop(move |app| {
                let l = app.global::<Live>();
                l.set_busy(false);
                l.set_pulling(false);
                toast(&app, result.map(|()| crate::lang::t("Модель Qwen готова").into()));
            });
        });
    });
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// Regression: readings and process names used to reach the cloud with both switches off.
    pub(crate) fn context_follows_the_switches(app: &AppWindow) {
        let mut o = Options::default();
        let off = sensor_context(app, &o);
        assert!(
            !off.contains("Процессор") && !off.contains("firefox"),
            "{off}"
        );
        o.processes = true;
        assert!(!sensor_context(app, &o).contains("firefox"));
        o.context = true;
        assert!(sensor_context(app, &o).contains("firefox"));
        o.processes = false;
        let sensors = sensor_context(app, &o);
        assert!(sensors.contains("Процессор") && !sensors.contains("firefox"));
    }
}
