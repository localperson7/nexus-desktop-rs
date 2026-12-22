//! One window drives every scenario: the Slint test platform can be installed only once.
use super::*;
use crate::telemetry::plot::HistorySample;
use i_slint_backend_testing::{
    AccessibleRole, ElementHandle, TestingBackend, TestingBackendOptions, mock_elapsed_time,
};
use std::path::Path;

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

fn element(app: &AppWindow, label: &str) -> ElementHandle {
    let found: Vec<_> = ElementHandle::find_by_accessible_label(app, label)
        .filter(|e| e.accessible_role() != Some(AccessibleRole::Text))
        .collect();
    assert_eq!(found.len(), 1, "«{label}» должен быть на странице один раз");
    found.into_iter().next().unwrap()
}

fn press(app: &AppWindow, label: &str) {
    element(app, label).invoke_accessible_default_action();
}

fn settle() {
    mock_elapsed_time(Duration::from_millis(600));
}

fn fill(app: &AppWindow) {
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
    l.set_output(channel(audio::Channel {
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

/// Writes a frame as PPM when `NEXUS_SHOTS` names a directory.
fn shot(app: &AppWindow, name: &str) -> Vec<u8> {
    let frame = app.window().take_snapshot().unwrap();
    if let Some(dir) = std::env::var_os("NEXUS_SHOTS") {
        let mut out = format!("P6\n{} {}\n255\n", frame.width(), frame.height()).into_bytes();
        out.extend(frame.as_slice().iter().flat_map(|p| [p.r, p.g, p.b]));
        std::fs::write(Path::new(&dir).join(format!("{name}.ppm")), out).unwrap();
    }
    frame.as_bytes().to_vec()
}

#[test]
fn window_scenarios() {
    slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
        mock_time: true,
        threading: false,
        renderer_name: Some("software".into()),
    })))
    .unwrap();
    let app = AppWindow::new().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nexus-rs/settings.json");
    let config = Arc::new(Mutex::new(AppConfig::default()));
    let store = path.clone();
    let save = move |c: &AppConfig| c.save_to(&store);
    let controls = TelemetryControls::new(1000);
    preferences::wire(&app, config.clone(), controls.clone(), save.clone());
    profiles(&app, config.clone(), save);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    chat::wire(&app, runtime.handle(), Arc::new(Notify::new()), config);
    fill(&app);
    app.show().unwrap();
    app.window().set_size(slint::PhysicalSize::new(1280, 780));

    profile_rules(&app, &path);
    settings_survive_restart(&app, &path, &controls);
    chat::tests::context_follows_the_switches(&app);
    assistant_is_honest(&app, &path);
    audio_controls_send_commands(&app);
    pages_render(&app);
    app.hide().unwrap();
}

fn profile_rules(app: &AppWindow, path: &Path) {
    let l = app.global::<Live>();
    let theme = app.global::<Theme>();
    let applied = Rc::new(RefCell::new(Vec::new()));
    let log = applied.clone();
    l.on_apply_profile(move |name, volume| log.borrow_mut().push((name.to_string(), volume)));

    app.set_active_page(8);
    settle();
    press(app, "Игровой");
    assert_eq!(AppConfig::load_from(path).active_profile, "Игровой");
    assert_eq!(applied.borrow().last(), Some(&("Игровой".into(), 55)));

    // Night borrows the neutral theme and gives the user's own one back.
    let before = (theme.get_preset(), theme.get_tint());
    press(app, "Ночной");
    assert_eq!((theme.get_preset(), theme.get_tint()), (3, 5));
    l.invoke_save();
    press(app, "Рабочий");
    assert_eq!((theme.get_preset(), theme.get_tint()), before);

    l.invoke_create(Preset {
        name: "Тест".into(),
        volume: -1,
        ..Default::default()
    });
    assert_eq!(l.get_active_profile(), "Тест");
    assert_eq!(applied.borrow().last(), Some(&("Тест".into(), -1)));
    l.invoke_create(Preset {
        name: "Тест".into(),
        ..Default::default()
    });
    assert!(!l.get_profile_error().is_empty(), "имя уже занято");
    l.invoke_remove("Тест".into());
    assert_eq!(AppConfig::load_from(path).active_profile, "Рабочий");
}

fn settings_survive_restart(app: &AppWindow, path: &Path, controls: &TelemetryControls) {
    let l = app.global::<Live>();
    let theme = app.global::<Theme>();
    app.set_active_page(7);
    settle();
    press(app, "Фиолетовая");
    press(app, "Зелёный");
    theme.set_glow(15.0);
    theme.set_radius(4.0);
    l.set_user_name("Алекс".into());
    l.set_startup(2);
    l.invoke_save();
    l.invoke_set_refresh(2000);
    l.invoke_set_reduced_motion(true);
    let saved = AppConfig::load_from(path);
    let o = &saved.options;
    assert_eq!(
        (o.theme, o.accent, o.glow, o.radius, o.start),
        (1, 4, 15, 4, 2)
    );
    assert_eq!(o.user_name, "Алекс");
    assert_eq!(saved.refresh_interval_ms, 2000);
    assert_eq!(controls.interval_ms.load(Ordering::Relaxed), 2000);
    assert!(saved.reduced_motion && theme.get_reduced_motion());

    // What a restart does: everything comes back from the file.
    theme.set_preset(0);
    theme.set_glow(99.0);
    preferences::apply(app, &saved);
    assert_eq!((theme.get_preset(), theme.get_glow()), (1, 15.0));

    l.invoke_set_reduced_motion(false);
    theme.set_preset(2);
    theme.set_tint(0);
    theme.set_glow(40.0);
    theme.set_radius(12.0);
    l.set_startup(0);
    l.invoke_save();

    l.invoke_toggle_monitoring();
    assert!(l.get_paused() && !controls.active.load(Ordering::Relaxed));
    l.invoke_toggle_monitoring();
    assert!(!l.get_paused());
}

fn assistant_is_honest(app: &AppWindow, path: &Path) {
    let l = app.global::<Live>();
    app.set_active_page(3);
    settle();
    l.invoke_diagnose(0);
    let answer = l.get_messages().row_data(1).unwrap();
    assert!(!answer.user && answer.body.contains("firefox"));

    l.invoke_credentials("http://example.invalid/v1".into(), "k".into(), "m".into());
    assert!(!l.get_cloud_ready(), "ключ не уходит по http");
    l.invoke_credentials(
        "https://example.invalid/v1".into(),
        "dummy".into(),
        "mock".into(),
    );
    assert!(l.get_cloud_ready());
    l.invoke_credentials("https://other.invalid/v1".into(), "".into(), "m".into());
    assert_eq!(
        l.get_endpoint(),
        "https://example.invalid/v1",
        "чужому серверу ключ не достаётся"
    );
    l.invoke_credentials(
        "https://example.invalid/v1".into(),
        "".into(),
        "mock-2".into(),
    );
    assert_eq!(AppConfig::load_from(path).options.key, "dummy");
    l.invoke_diagnose(1);
    l.invoke_set_cloud(true);
    assert_eq!(
        l.get_messages().row_count(),
        0,
        "местная беседа не уходит в облако"
    );
    assert!(AppConfig::load_from(path).options.cloud);
    l.invoke_forget();
    assert!(!l.get_cloud());
    assert!(AppConfig::load_from(path).options.key.is_empty());

    // No model: the question is refused, not shown as sent.
    l.set_ollama(false);
    l.invoke_send("Привет".into());
    assert!(!l.get_chat_state().is_empty() && !l.get_busy());
    l.set_chat_state("".into());

    // The same through the field: the typed question must stay there.
    let field = element(app, "Вопрос");
    field.set_accessible_value("Привет");
    settle();
    press(app, "Отправить");
    assert!(!l.get_chat_state().is_empty());
    assert_eq!(element(app, "Вопрос").accessible_value().unwrap(), "Привет");
    element(app, "Вопрос").set_accessible_value("");
    l.set_chat_state("".into());
    l.set_ollama(true);

    let names = l.get_models();
    l.set_models(model(["qwen3:4b".into(), "gemma3:4b".into()]));
    l.invoke_choose_model(1);
    assert_eq!(
        (l.get_model_index(), l.get_model_name().as_str()),
        (1, "gemma3:4b")
    );
    assert_eq!(AppConfig::load_from(path).options.local_model, "gemma3:4b");
    l.invoke_choose_model(0);
    assert_eq!(l.get_model_index(), 0);
    l.set_models(names);
}

fn audio_controls_send_commands(app: &AppWindow) {
    let l = app.global::<Live>();
    let calls = Rc::new(RefCell::new(Vec::new()));
    let log = calls.clone();
    l.on_audio(move |mic, kind, value| log.borrow_mut().push((mic, kind, value)));
    app.set_active_page(1);
    settle();
    element(app, "Громкость выхода").invoke_accessible_increment_action();
    press(app, "Выключить звук");
    assert!(
        matches!(
            calls.borrow().as_slice(),
            [(false, 0, 65..=70), (false, 1, 0)]
        ),
        "{calls:?}"
    );

    // Regression: after the first use a row kept its own number, even for another program.
    let row = "Громкость: Плеер";
    element(app, row).invoke_accessible_increment_action();
    let mut rows: Vec<Stream> = l.get_streams().iter().collect();
    let before = rows[0].clone();
    rows[0].volume = 20;
    update_rows(l.get_streams(), rows.clone(), |_| unreachable!());
    settle();
    assert_eq!(element(app, row).accessible_value().unwrap(), "20");
    rows[0] = before;
    update_rows(l.get_streams(), rows, |_| unreachable!());
    settle();
}

fn pages_render(app: &AppWindow) {
    let l = app.global::<Live>();
    let theme = app.global::<Theme>();
    l.set_downloads(model([FileRow {
        name: "Обзор ядра Linux 7.3.mp4".into(),
        path: "/tmp/a.mp4".into(),
        size: "184 МБ".into(),
    }]));
    let sizes = [
        (960, 640),
        (1200, 780),
        (1366, 768),
        (1920, 1080),
        (2560, 1440),
    ];
    for (w, h) in sizes {
        app.window().set_size(slint::PhysicalSize::new(w, h));
        let mut previous = Vec::new();
        for page in 0..9 {
            app.set_active_page(page);
            settle();
            let frame = shot(app, &format!("{w}x{h}-{page}"));
            assert_eq!(frame.len(), (w * h * 4) as usize);
            assert!(
                previous != frame,
                "страница {page} не отличается от предыдущей"
            );
            previous = frame;
        }
    }
    app.window().set_size(slint::PhysicalSize::new(1200, 780));
    for (preset, tint) in [(0, 1), (1, 2), (3, 5), (2, 4)] {
        for mode in [0, 1] {
            theme.set_preset(preset);
            theme.set_tint(tint);
            theme.set_mode(mode);
            for page in [0, 1, 7] {
                app.set_active_page(page);
                settle();
                shot(app, &format!("theme{preset}{mode}-{page}"));
            }
        }
    }
    theme.set_preset(2);
    theme.set_tint(0);
    theme.set_mode(0);

    // States that the resting pages do not show.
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
    l.set_busy(true);
    l.set_cloud(true);
    l.set_attach(true);
    app.set_active_page(3);
    settle();
    shot(app, "state-chat");
    l.set_busy(false);
    l.set_cloud(false);
    l.set_source("/home/user/Видео/отпуск.mov".into());
    l.invoke_preview("/home/user/Видео/отпуск.mov".into(), 0);
    l.set_source_name("отпуск.mov".into());
    l.set_destination_name("отпуск.mp4".into());
    l.set_destination_folder("/home/user/Видео".into());
    l.set_working(true);
    l.set_fraction(0.42);
    app.set_active_page(5);
    settle();
    shot(app, "state-convert");
    l.set_working_download(true);
    l.set_media_speed("12,4 МБ/с".into());
    l.set_media_eta("00:41".into());
    l.set_player("VLC".into());
    l.set_title("Утренний эфир".into());
    app.set_active_page(6);
    settle();
    shot(app, "state-download");
    l.set_working(false);
    l.set_otp_code("482910".into());
    l.set_otp_source("Уведомление, Telegram".into());
    l.set_picked_hex("#00E5FF".into());
    l.set_picked_color(slint::Color::from_rgb_u8(0, 229, 255));
    app.set_active_page(4);
    settle();
    press(app, "Настроить");
    settle();
    shot(app, "state-automation");
    app.set_active_page(8);
    settle();
    press(app, "Новый профиль");
    settle();
    shot(app, "state-profile");
    app.set_active_page(0);
    settle();
    toast(
        app,
        Err("Не удалось сохранить снимок: в папке нет места".into()),
    );
    settle();

    let with_toast = shot(app, "state-toast");
    mock_elapsed_time(Duration::from_secs(8));
    settle();
    assert!(
        with_toast != shot(app, "state-toast-gone"),
        "сообщение само исчезает"
    );
    let t = app.global::<Telemetry>();
    t.set_has_gpu(false);
    t.set_gpu(-1.0);
    t.set_processes(ModelRc::default());
    l.set_paused(true);
    l.set_streams(ModelRc::default());
    app.set_active_page(2);
    settle();
    shot(app, "state-nogpu");
    app.set_active_page(1);
    settle();
    shot(app, "state-silent");
}
