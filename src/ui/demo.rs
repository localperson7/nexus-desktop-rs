//! Invented readings for tests, screenshots and looking at the interface without touching the
//! computer. Compiled only for tests and with the `demo` feature.
use super::*;
use crate::audio;

pub(super) fn fill(app: &AppWindow) {
    let t = app.global::<Telemetry>();
    t.set_ready(true);
    t.set_cpu(24.0);
    t.set_cpu_model("AMD Ryzen 7 9800X3D".into());
    t.set_cpu_cores_text("8 ядер, 16 потоков".into());
    t.set_cpu_temp("48 °C".into());
    t.set_cpu_freq("5,2 ГГц".into());
    t.set_cores(model((0..16).map(|i| Core {
        label: i.to_string().into(),
        usage: 6.0 + ((i * 23) % 62) as f32,
    })));
    t.set_has_gpu(true);
    t.set_gpu(37.0);
    t.set_gpu_name("GeForce RTX 5070 Ti".into());
    t.set_gpu_temp("52 °C".into());
    t.set_gpu_power("72 Вт".into());
    t.set_vram(26.0);
    t.set_vram_text("4,2 из 16,0 ГБ".into());
    t.set_ram(58.0);
    t.set_ram_text("18,1 из 31,2 ГБ".into());
    t.set_swap_text("Подкачка 0,4 ГБ".into());
    t.set_disk(45.0);
    t.set_disk_text("450 из 931 ГБ".into());
    t.set_disks(model([
        Storage {
            mount: "/".into(),
            fs: "btrfs".into(),
            usage: 45.0,
            capacity: "450 из 931 ГБ".into(),
        },
        Storage {
            mount: "/mnt/games".into(),
            fs: "ext4".into(),
            usage: 82.0,
            capacity: "1,5 из 1,8 ТБ".into(),
        },
    ]));
    t.set_processes(model(
        [
            ("firefox", "4,8%", "642 МБ"),
            ("nexus-desktop-rs", "2,1%", "68,4 МБ"),
            ("Hyprland", "1,4%", "88,1 МБ"),
            ("telegram-desktop", "0,9%", "312 МБ"),
            ("pipewire", "0,3%", "24,0 МБ"),
        ]
        .map(|(name, cpu, memory)| Process {
            name: name.into(),
            pid: "1420".into(),
            cpu: cpu.into(),
            memory: memory.into(),
        }),
    ));
    t.set_os("CachyOS · Linux 7.3.9".into());
    t.set_uptime("4 ч 12 мин".into());
    t.set_clock("Вт, 22 декабря, 19:40".into());
    t.set_self_memory("68 МБ".into());
    t.set_state("РАБОТА".into());
    t.set_state_note("Видеокарта загружена на 37%".into());
    t.set_span("1 мин".into());
    let history = wire_plot(app);
    for i in 0..60 {
        let x = i as f32 / 9.0;
        history.borrow_mut().push(HistorySample {
            cpu: Some(24.0 + 14.0 * (x * 2.1).sin() + 7.0 * (x * 5.3).cos()),
            gpu: Some(37.0 + 12.0 * (x * 0.8 + 1.2).sin()),
            ram: Some(56.0 + 2.0 * (x * 0.5).sin()),
        });
    }
    t.set_tick(1);

    let l = app.global::<Live>();
    l.set_user_name("Алекс".into());
    l.set_version(env!("CARGO_PKG_VERSION").into());
    l.set_config_path("~/.config/nexus-rs/settings.json".into());
    l.set_output(live::channel(audio::Channel {
        devices: vec![
            (12, "Наушники USB".into()),
            (13, "Динамики монитора".into()),
        ],
        selected: Some(0),
        level: Some((64, false)),
    }));
    l.set_streams(model([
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
    ]));
    l.set_vu_active(true);
    l.set_vu_left(0.72);
    l.set_vu_right(0.66);
    l.set_vu_db_left("−17".into());
    l.set_vu_db_right("−20".into());
    l.set_tools_missing(1);
    l.set_tools(model(
        [
            ("wl-clipboard", "буфер обмена и раскладка", true),
            ("grim slurp", "снимки и текст с экрана", true),
            ("tesseract", "распознавание текста", true),
            ("tesseract-data-rus", "русский текст с экрана", false),
            ("ffmpeg", "конвертер", true),
            ("yt-dlp", "загрузка видео", true),
        ]
        .map(|(name, purpose, found)| Tool {
            name: name.into(),
            purpose: purpose.into(),
            found,
        }),
    ));
    l.set_has_ffmpeg(true);
    l.set_has_ytdlp(true);
    l.set_ollama(true);
    l.set_ollama_text("Ollama 0.9.2 работает".into());
    l.set_models(model(["qwen3:4b".into(), "gemma3:12b".into()]));
    l.set_model_index(0);
    l.set_has_qwen(true);
    l.set_clean(true);
    l.set_hotkey_layout(true);
    l.set_hotkey_word(true);
    l.set_rules("kitty=0,telegram=1".into());
}

pub(super) fn talk(app: &AppWindow) {
    let l = app.global::<Live>();
    l.set_messages(model([
        Entry {
            user: true,
            body: "Почему шумит вентилятор?".into(),
        },
        Entry {
            user: false,
            body: "Процессор загружен на 24% и нагрет до 48 °C, это обычные значения. Проверьте кривую вентилятора в BIOS. ".repeat(3).into(),
        },
        Entry {
            user: true,
            body: "Спасибо".into(),
        },
        Entry::default(),
    ]));
}

/// Drives a running window by lines from standard input, for example `page 3` or `mode 1`.
#[cfg(feature = "demo")]
pub(super) fn listen(app: &AppWindow) {
    fill(app);
    let weak = app.as_weak();
    std::thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            let _ = weak.upgrade_in_event_loop(move |app| obey(&app, &line));
        }
    });
}

#[cfg(feature = "demo")]
fn obey(app: &AppWindow, line: &str) {
    let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
    let n: f32 = rest.parse().unwrap_or_default();
    let (t, l) = (app.global::<Telemetry>(), app.global::<Live>());
    let theme = app.global::<Theme>();
    match word {
        "page" => app.set_active_page(n as i32),
        "mode" => theme.set_mode(n as i32),
        "matter" => theme.set_matter(n),
        "quality" => theme.set_quality(n as i32),
        "still" => theme.set_reduced_motion(n > 0.0),
        "cpu" => t.set_cpu(n),
        "gpu" => t.set_gpu(n),
        "ram" => t.set_ram(n),
        "state" => t.set_state(rest.into()),
        "profile" => l.invoke_select_profile(rest.into()),
        "edit" => l.set_editing(n > 0.0),
        "sound" => {
            l.set_vu_left(n);
            l.set_vu_right(n * 0.85);
        }
        "silent" => l.set_streams(ModelRc::default()),
        "talk" => talk(app),
        "busy" => l.set_busy(n > 0.0),
        "cloud" => l.set_cloud(n > 0.0),
        "code" => {
            l.set_otp_code("482910".into());
            l.set_otp_source("Уведомление, Telegram".into());
        }
        "file" => {
            l.set_source(rest.into());
            l.set_source_name("отпуск.mov".into());
            l.set_source_kind("MOV".into());
            l.set_destination_name("отпуск.mp4".into());
            l.set_destination_folder("/home/user/Видео".into());
        }
        "click" => {
            use slint::platform::{PointerEventButton, WindowEvent};
            let mut at = rest.split(',').filter_map(|n| n.trim().parse::<f32>().ok());
            if let (Some(x), Some(y)) = (at.next(), at.next()) {
                let position = slint::LogicalPosition::new(x, y);
                let button = PointerEventButton::Left;
                for event in [
                    WindowEvent::PointerMoved { position },
                    WindowEvent::PointerPressed { position, button },
                    WindowEvent::PointerReleased { position, button },
                ] {
                    app.window().dispatch_event(event);
                }
            }
        }
        "pictures" => {
            if let Ok(image) = slint::Image::load_from_path(rest.as_ref()) {
                l.set_source_image(image.clone());
                l.set_result_image(image);
                l.set_has_source_image(true);
                l.set_has_result_image(true);
                l.set_source_size("8,4 МБ".into());
                l.set_result_size("1,9 МБ".into());
                l.set_converted(true);
            }
        }
        "work" => {
            l.set_working(n > 0.0);
            l.set_working_download(app.get_active_page() == 6);
            l.set_fraction(n);
            l.set_media_speed("12,4 МБ/с".into());
            l.set_media_eta("00:41".into());
        }
        "player" => {
            l.set_player("VLC".into());
            l.set_title("Утренний эфир".into());
            l.set_playback("Playing".into());
        }
        "toast" => toast(
            app,
            Err("Не удалось сохранить снимок: в папке нет места".into()),
        ),
        "nogpu" => {
            t.set_has_gpu(false);
            t.set_gpu(-1.0);
            t.set_vram(-1.0);
        }
        _ => eprintln!("Неизвестная команда: {line}"),
    }
}
