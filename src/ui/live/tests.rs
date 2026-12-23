//! One window drives every scenario: the Slint test platform can be installed only once.
use super::*;
use crate::ui::demo::{fill, talk};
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
    let mut old = AppConfig::default();
    // Choices made in the interface of 0.2; none of them is a default.
    let o = &mut old.options;
    // This scenario starts with an existing Russian profile, regardless of host locale.
    o.language = "ru".into();
    (o.theme, o.accent, o.glow, o.radius, o.opacity) = (1, 4, 15, 4, 70);
    let config = Arc::new(Mutex::new(old));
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

    shortcuts_work_everywhere(&app);
    profile_rules(&app, &path);
    settings_survive_restart(&app, &path, &controls);
    chat::tests::context_follows_the_switches(&app);
    assistant_is_honest(&app, &path);
    audio_controls_send_commands(&app);
    // Capture fully visible settled pages; animation timing is covered separately.
    app.global::<Theme>().set_reduced_motion(true);
    pages_render(&app);
    living_matter_matrix(&app, &path);
    crowded_audio(&app);
    system_and_files(&app);
    app.hide().unwrap();
}

fn shortcuts_work_everywhere(app: &AppWindow) {
    use slint::platform::{Key, WindowEvent};
    let hold = |held: &[Key], text: &str| {
        let text = slint::SharedString::from(text);
        for k in held {
            let text = (*k).into();
            app.window()
                .dispatch_event(WindowEvent::KeyPressed { text });
        }
        app.window()
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        app.window()
            .dispatch_event(WindowEvent::KeyReleased { text });
        for k in held {
            let text = (*k).into();
            app.window()
                .dispatch_event(WindowEvent::KeyReleased { text });
        }
    };
    let ran = Rc::new(RefCell::new(Vec::new()));
    let l = app.global::<Live>();
    let log = ran.clone();
    l.on_run_ocr(move || log.borrow_mut().push("ocr"));
    let log = ran.clone();
    l.on_run_color_picker(move || log.borrow_mut().push("picker"));

    // In the order of the names at the top of the window.
    for (key, page) in [0, 2, 1, 3, 4, 8, 5, 6, 7].into_iter().enumerate() {
        hold(&[Key::Control], &(key + 1).to_string());
        settle();
        assert_eq!(app.get_active_page(), page, "Ctrl+{}", key + 1);
    }
    hold(&[Key::Control, Key::Shift], "O");
    hold(&[Key::Control, Key::Shift], "З");
    assert_eq!(*ran.borrow(), ["ocr", "picker"]);

    // Escape puts a message away and leaves the page alone.
    l.set_toast_open(true);
    hold(&[], &slint::SharedString::from(Key::Escape));
    assert!(!l.get_toast_open());
    app.set_active_page(0);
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

    // Night borrows the dark scene and gives the user's own one back.
    theme.set_mode(1);
    l.invoke_save();
    press(app, "Ночной");
    assert_eq!(theme.get_mode(), 0);
    l.invoke_save();
    press(app, "Рабочий");
    assert_eq!(theme.get_mode(), 1);
    theme.set_mode(0);
    l.invoke_save();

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
    press(app, "Светлое");
    press(app, "Материя");
    settle();
    press(app, "Экономия");
    element(app, "Сила материи").invoke_accessible_decrement_action();
    l.set_user_name("Алекс".into());
    l.set_startup(2);
    l.invoke_save();
    l.invoke_set_refresh(2000);
    l.invoke_set_reduced_motion(true);
    let saved = AppConfig::load_from(path);
    let o = &saved.options;
    assert_eq!((o.mode, o.quality, o.matter, o.start), (1, 2, 75, 2));
    // What 0.2 needs stays in the file for it.
    assert_eq!(
        (o.theme, o.accent, o.glow, o.radius, o.opacity),
        (1, 4, 15, 4, 70)
    );
    assert_eq!(o.user_name, "Алекс");
    assert_eq!(saved.refresh_interval_ms, 2000);
    assert_eq!(controls.interval_ms.load(Ordering::Relaxed), 2000);
    assert!(saved.reduced_motion && theme.get_reduced_motion());

    // What a restart does: everything comes back from the file.
    theme.set_mode(0);
    theme.set_matter(99.0);
    preferences::apply(app, &saved);
    assert_eq!((theme.get_mode(), theme.get_matter()), (1, 75.0));

    // The language changes at once, everywhere, and stays.
    press(app, "Вид");
    settle();
    press(app, "English");
    settle();
    assert!(AppConfig::load_from(path).options.english());
    assert_eq!(crate::lang::t("Код скопирован"), "Code copied");
    element(app, "Language");
    press(app, "Русский");
    settle();
    element(app, "Язык");

    l.invoke_set_reduced_motion(false);
    theme.set_mode(0);
    theme.set_quality(1);
    theme.set_matter(80.0);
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
    // Answers are written at the pace of the wall clock, which stands still here.
    let theme = app.global::<Theme>();
    theme.set_reduced_motion(true);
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
    theme.set_reduced_motion(false);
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
    let mixed = Rc::new(RefCell::new(Vec::new()));
    let log = mixed.clone();
    l.on_mix(move |voice, v| log.borrow_mut().push((voice.id, voice.name.to_string(), v)));
    let sound = |volume| crate::audio::Sound {
        id: 32,
        program: "Плеер".into(),
        title: String::new(),
        volume,
        muted: false,
    };
    desk::show(app, vec![sound(45)]);
    let row = "Громкость: Плеер";
    element(app, row).invoke_accessible_increment_action();
    settle();
    assert_eq!(
        mixed.borrow().last(),
        Some(&(32, "Плеер".to_string(), 50)),
        "{mixed:?}"
    );
    desk::show(app, vec![sound(20)]);
    settle();
    assert_eq!(element(app, row).accessible_value().unwrap(), "20");
    press(app, "Выключить: Плеер");
    assert_eq!(mixed.borrow().last().unwrap().2, -1);
}

fn pages_render(app: &AppWindow) {
    let l = app.global::<Live>();
    let theme = app.global::<Theme>();
    fill(app);
    settle();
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
    for page in 0..9 {
        app.set_active_page(page);
        let frames = [0, 1].map(|mode| {
            theme.set_mode(mode);
            settle();
            shot(app, &format!("scene{mode}-{page}"))
        });
        assert!(frames[0] != frames[1], "сцены страницы {page} одинаковы");
    }
    theme.set_mode(0);

    // States that the resting pages do not show.
    talk(app);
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
    app.set_active_page(4);
    settle();
    press(app, "Буфер");
    settle();
    l.set_text_mode(true);
    l.set_clip_original("File not found".into());
    settle();
    element(app, "На русский");
    element(app, "На английский");
    element(app, "Объяснить");
    shot(app, "local-text");
    press(app, "Отмена");
    settle();
    assert!(!l.get_text_mode() && l.get_clip_original().is_empty());
    l.set_clip_original("ghbdtn".into());
    l.set_clip_result("привет".into());
    settle();
    element(app, "Заменить в буфере");
    shot(app, "clipboard-preview");
    l.set_otp_code("482910".into());
    l.set_otp_source("Уведомление, Telegram".into());
    l.set_picked_hex("#00E5FF".into());
    l.set_picked_color(slint::Color::from_rgb_u8(0, 229, 255));
    settle();
    element(app, "Очистить оформление в буфере");
    press(app, "Код получен");
    settle();
    assert!(l.get_clip_result().is_empty() && l.get_clip_original().is_empty());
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
    assert!(l.get_toast_open());
    // Errors remain readable for 12 seconds, unlike success notifications.
    mock_elapsed_time(Duration::from_secs(13));
    settle();
    assert!(!l.get_toast_open());
    assert!(
        with_toast != shot(app, "state-toast-gone"),
        "сообщение само исчезает"
    );
    let t = app.global::<Telemetry>();
    t.set_has_gpu(false);
    t.set_gpu(-1.0);
    t.set_processes(ModelRc::default());
    l.set_paused(true);
    desk::show(app, Vec::new());
    app.set_active_page(2);
    settle();
    shot(app, "state-nogpu");
    app.set_active_page(1);
    settle();
    shot(app, "state-silent");
}

/// Physical scale factors from the compositor, at a 960×640 logical window.
/// The software testing backend verifies layout and controls, not the OpenGL matter.
fn living_matter_matrix(app: &AppWindow, path: &Path) {
    use slint::platform::WindowEvent;
    let l = app.global::<Live>();
    let theme = app.global::<Theme>();
    let sections = [
        "Пульт",
        "Монитор",
        "Звук",
        "Интеллект",
        "Автоматика",
        "Профили",
        "Конвертер",
        "Видео",
        "Настройки",
    ];
    let pages = [0, 2, 1, 3, 4, 8, 5, 6, 7];
    l.set_editing(false);
    l.set_working(false);
    l.set_working_download(false);
    l.set_paused(false);
    l.set_strain(0);
    for language in [0, 1] {
        l.invoke_set_language(language);
        assert_eq!(AppConfig::load_from(path).options.english(), language == 1);
        // Refresh the test fixture just as the production language callback does.
        show_profiles(app, &AppConfig::load_from(path));
        fill(app);
        theme.set_reduced_motion(true);
        for mode in [0, 1] {
            theme.set_mode(mode);
            for scale in [1.5, 2.0] {
                app.window()
                    .dispatch_event(WindowEvent::ScaleFactorChanged {
                        scale_factor: scale,
                    });
                let width = (960.0 * scale) as u32;
                let height = (640.0 * scale) as u32;
                app.window()
                    .set_size(slint::PhysicalSize::new(width, height));
                // The testing adapter's set_size treats physical pixels as logical.
                // Deliver the logical resize the Wayland backend would send.
                app.window().dispatch_event(WindowEvent::Resized {
                    size: slint::LogicalSize::new(960.0, 640.0),
                });
                settle();
                let mut last_right = 0.0;
                for section in sections {
                    let tab = element(app, crate::lang::t(section));
                    let x = tab.absolute_position().x;
                    let right = x + tab.size().width;
                    assert!(
                        x >= last_right - 1.0 && right <= 960.0,
                        "tab {section}: {x}..{right}"
                    );
                    last_right = right;
                }
                for (section, page) in sections.into_iter().zip(pages) {
                    press(app, crate::lang::t(section));
                    settle();
                    assert_eq!(app.get_active_page(), page);
                    let frame = shot(app, &format!("matrix-{language}-{mode}-{scale}-{page}"));
                    assert_eq!(frame.len(), (width * height * 4) as usize);
                }
            }
        }
    }
    l.invoke_set_language(0);
    theme.set_reduced_motion(false);
    app.window()
        .dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: 1.0 });
}

/// A long mixer must remain navigable without touching a live sound server.
fn crowded_audio(app: &AppWindow) {
    app.global::<Theme>().set_reduced_motion(true);
    app.window().set_size(slint::PhysicalSize::new(960, 640));
    app.set_active_page(1);
    let sounds = (0..24)
        .map(|id| crate::audio::Sound {
            id: 100 + id,
            program: if id < 4 {
                "Browser".into()
            } else {
                format!("Player {id}")
            },
            title: if id < 4 {
                format!("Tab {id}")
            } else {
                String::new()
            },
            volume: 42,
            muted: false,
        })
        .collect();
    desk::show(app, sounds);
    desk::unfold(app, "Browser");
    settle();
    assert_eq!(app.global::<Live>().get_voices().row_count(), 25);
    let first = element(app, "Громкость: Browser");
    assert!(
        ElementHandle::find_by_accessible_label(app, "Громкость: Player 23")
            .next()
            .is_none()
    );
    shot(app, "crowded-audio-start");
    first.scroll(0.0, -10000.0);
    settle();
    let last = element(app, "Громкость: Player 23");
    assert!(
        last.absolute_position().x >= 0.0
            && last.absolute_position().x + last.size().width <= 960.0
    );
    shot(app, "crowded-audio-end");
}

/// Downloads, an archive and a load that lasts: in both languages, both scenes, the smallest
/// window and without motion. No folder is read and no program is started.
fn system_and_files(app: &AppWindow) {
    use crate::automations::archive;
    use crate::lang::t;
    use slint::platform::{Key, WindowEvent};
    let l = app.global::<Live>();
    let theme = app.global::<Theme>();
    app.window().set_size(slint::PhysicalSize::new(960, 640));
    let asked = Rc::new(RefCell::new(Vec::<String>::new()));
    let log = asked.clone();
    l.on_list_recent(move || log.borrow_mut().push("список".into()));
    let log = asked.clone();
    l.on_copy_path(move |p| log.borrow_mut().push(format!("путь {p}")));
    let log = asked.clone();
    l.on_read_archive(move |p| log.borrow_mut().push(format!("архив {p}")));
    let log = asked.clone();
    l.on_action(move |id| log.borrow_mut().push(format!("действие {id}")));
    let absent = |label: &str| {
        ElementHandle::find_by_accessible_label(app, label)
            .next()
            .is_none()
    };
    let long =
        "Очень длинное имя файла, которое не помещается в строку целиком ни при каком окне.tar.zst";
    let file = |name: &str, archive| Fetched {
        name: name.into(),
        path: format!("/tmp/Загрузки/{name}").into(),
        note: "1,2 МБ, 5 мин назад".into(),
        archive,
    };
    for language in [0, 1] {
        l.invoke_set_language(language);
        // A change of language applies the saved settings anew.
        theme.set_reduced_motion(true);
        fill(app);
        for mode in [0, 1] {
            theme.set_mode(mode);
            app.set_active_page(4);
            settle();
            press(app, t("Система"));
            settle();
            asked.borrow_mut().clear();
            press(app, t("Показать загрузки"));
            assert!(l.get_recent_open() && l.get_recent_busy());
            l.set_recent_busy(false);
            l.set_recent(model([file(long, true), file("отчёт.pdf", false)]));
            settle();
            press(app, &crate::tr!("Скопировать путь: {}", "отчёт.pdf"));
            assert!(absent(&crate::tr!("Что внутри: {}", "отчёт.pdf")));
            let look = element(app, &crate::tr!("Что внутри: {}", long));
            let copy = element(app, &crate::tr!("Скопировать путь: {}", long));
            assert!(look.absolute_position().x + look.size().width <= copy.absolute_position().x);
            shot(app, &format!("files-list-{language}-{mode}"));
            let edge = copy.absolute_position().x + copy.size().width;
            let switch = element(app, t("Подсказывать о долгой нагрузке"));
            let rest = switch.absolute_position().x + switch.size().width;
            assert!(
                (edge - rest).abs() < 8.0,
                "длинное имя раздвигает строку: {edge}, {rest}"
            );
            press(app, &crate::tr!("Что внутри: {}", long));
            press(app, t("Открыть загрузки"));
            assert_eq!(
                *asked.borrow(),
                [
                    "список".to_string(),
                    "путь /tmp/Загрузки/отчёт.pdf".into(),
                    format!("архив /tmp/Загрузки/{long}"),
                    "действие 3".into()
                ]
            );
            let item = |name: &str, size, outside| archive::Item {
                name: name.into(),
                size,
                outside,
            };
            files::show_listing(
                app,
                &archive::Listing {
                    items: vec![
                        item("../../.bashrc", 512, true),
                        item("проект/README.md", 4096, false),
                        item("проект/данные.bin", 6 << 30, false),
                    ],
                    files: 240,
                    total: 6 << 30,
                    outside: 1,
                    partial: false,
                },
                1 << 20,
            );
            settle();
            assert!(!l.get_archive_busy());
            assert!(l.get_archive_warning().contains("6144"));
            assert_eq!(
                l.get_archive_more(),
                crate::tr!("Показаны первые {}", 3).as_str()
            );
            shot(app, &format!("files-{language}-{mode}"));
            // Escape puts the archive away and leaves the list.
            for event in [
                WindowEvent::KeyPressed {
                    text: Key::Escape.into(),
                },
                WindowEvent::KeyReleased {
                    text: Key::Escape.into(),
                },
            ] {
                app.window().dispatch_event(event);
            }
            settle();
            assert!(l.get_archive_path().is_empty() && l.get_archive_rows().row_count() == 0);
            assert_eq!(l.get_recent().row_count(), 2);

            // An archive chosen from the disk is shown in its own place.
            l.invoke_look_inside("/tmp/x.zip".into(), "x.zip".into(), true);
            settle();
            shot(app, &format!("files-picked-{language}-{mode}"));
            press(app, t("Закрыть архив"));
            settle();

            // Nothing of it outlives the section.
            press(app, t("Экран"));
            settle();
            assert!(!l.get_recent_open() && l.get_recent().row_count() == 0);

            // The word about a load: only when it is wanted, and it leads to the processes.
            let words = t("Память занята больше минуты. Открыть монитор");
            l.set_strain(3);
            l.set_gpu(false);
            settle();
            assert!(!l.get_alert() && absent(words));
            l.set_gpu(true);
            l.set_quiet(true);
            assert!(!l.get_alert(), "тихий профиль");
            l.set_quiet(false);
            l.set_paused(true);
            assert!(!l.get_alert(), "датчики на паузе");
            l.set_paused(false);
            settle();
            shot(app, &format!("strain-{language}-{mode}"));
            let ranked = Rc::new(std::cell::Cell::new(false));
            let seen = ranked.clone();
            l.on_rank(move |by_memory| seen.set(by_memory));
            press(app, words);
            settle();
            assert_eq!((app.get_active_page(), l.get_lead()), (2, 2));
            assert!(ranked.get(), "процессы по памяти");
            shot(app, &format!("strain-monitor-{language}-{mode}"));
            l.set_strain(0);
            l.set_gpu(false);
            l.set_lead(0);
            settle();
            assert!(absent(words) && !ranked.get());
        }
    }
    l.invoke_set_language(0);
    theme.set_mode(0);
    theme.set_reduced_motion(false);
}
