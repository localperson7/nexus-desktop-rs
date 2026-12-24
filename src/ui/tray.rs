//! Tray icon: closing the window leaves Untitled Desktop running, so global shortcuts keep working.
use super::*;
use crate::actions::{Linux, Runner};
use tokio::runtime::Handle;

thread_local! {
    /// The icon disappears when this is dropped.
    static ICON: RefCell<Option<Tray>> = const { RefCell::new(None) };
}

/// Whether a panel is showing tray icons right now. Without one a hidden window is lost.
async fn panel_ready() -> bool {
    const WATCHER: &str = "org.kde.StatusNotifierWatcher";
    Linux
        .run(
            "busctl",
            &[
                "--user",
                "get-property",
                WATCHER,
                "/StatusNotifierWatcher",
                WATCHER,
                "IsStatusNotifierHostRegistered",
            ],
        )
        .await
        .is_ok_and(|reply| reply == "b true")
}

/// Shows the window, or brings it to the front when it is already open.
pub(super) fn open(app: &AppWindow, rt: &Handle) {
    if let Err(e) = app.show() {
        eprintln!("{}", crate::tr!("Не удалось открыть окно: {}", e));
    }
    rt.spawn(async {
        // A new window needs a moment to appear in Hyprland.
        tokio::time::sleep(Duration::from_millis(200)).await;
        let _ = crate::hypr::focus_window().await;
    });
}

fn quit() {
    let _ = slint::quit_event_loop();
}

fn label(tray: &Tray) {
    tray.set_open_text(crate::lang::t("Открыть Untitled Desktop").into());
    tray.set_quit_text(crate::lang::t("Выйти").into());
}

pub(super) fn respeak() {
    ICON.with_borrow(|icon| icon.as_ref().map(label));
}

pub(super) fn remove() {
    ICON.with(|icon| icon.borrow_mut().take());
}

fn create(app: &AppWindow, rt: &Handle) -> Result<(), slint::PlatformError> {
    let tray = Tray::new()?;
    let (weak, handle) = (app.as_weak(), rt.clone());
    label(&tray);
    let show = move || {
        if let Some(app) = weak.upgrade() {
            open(&app, &handle);
        }
    };
    tray.on_open(show);
    tray.on_quit(quit);
    tray.show()?;
    ICON.with(|icon| *icon.borrow_mut() = Some(tray));
    Ok(())
}

/// Keeps the icon in step with the setting. The panel may start later than Untitled Desktop.
async fn keep_icon(app: slint::Weak<AppWindow>, rt: Handle, mut wanted: watch::Receiver<bool>) {
    let mut shown = false;
    let mut tries = 0u32;
    loop {
        let want = *wanted.borrow_and_update();
        let mut pause = None;
        if want && !shown {
            if panel_ready().await {
                let handle = rt.clone();
                let made = app.upgrade_in_event_loop(move |a| {
                    if let Err(e) = create(&a, &handle) {
                        eprintln!("{}", crate::tr!("Значок в трее не создан: {}", e));
                    }
                });
                if made.is_err() {
                    return;
                }
                shown = true;
            } else {
                tries += 1;
                pause = Some(Duration::from_secs(if tries < 20 { 3 } else { 30 }));
            }
        } else if !want && shown {
            let _ = app.upgrade_in_event_loop(|_| remove());
            shown = false;
        }
        let wait = async {
            match pause {
                Some(time) => tokio::time::sleep(time).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            changed = wanted.changed() => if changed.is_err() { return },
            _ = wait => {}
        }
    }
}

/// `on_hidden` runs after the window has gone to the tray.
pub(super) fn wire(
    app: &AppWindow,
    rt: &Handle,
    config: Arc<Mutex<AppConfig>>,
    on_hidden: impl Fn() + 'static,
) {
    let l = app.global::<Live>();
    let (wanted, changes) = watch::channel(l.get_keep_in_tray());
    let weak = app.as_weak();
    l.on_tray_changed(move || {
        if let Some(app) = weak.upgrade() {
            wanted.send_replace(app.global::<Live>().get_keep_in_tray());
        }
    });
    rt.spawn(keep_icon(app.as_weak(), rt.clone(), changes));

    let weak = app.as_weak();
    l.on_to_tray(move || {
        let Some(app) = weak.upgrade() else { return };
        if !ICON.with(|icon| icon.borrow().is_some()) {
            return quit();
        }
        let _ = app.hide();
        on_hidden();
        let mut cfg = config.lock().unwrap();
        if !cfg.options.tray_explained {
            cfg.options.tray_explained = true;
            let _ = cfg.save();
            app.global::<Live>().invoke_explain_tray();
        }
    });
    let handle = rt.clone();
    l.on_explain_tray(move || {
        handle.spawn(crate::automations::notify(crate::lang::t(
            "Untitled Desktop остался в трее, сочетания клавиш работают. Закрыть совсем: меню значка, «Выйти»",
        )));
    });

    let (weak, handle) = (app.as_weak(), rt.clone());
    app.window().on_close_requested(move || {
        let keep = weak
            .upgrade()
            .is_some_and(|a| a.global::<Live>().get_keep_in_tray());
        if !keep {
            quit();
            return slint::CloseRequestResponse::HideWindow;
        }
        let weak = weak.clone();
        handle.spawn(async move {
            let ready = panel_ready().await;
            let _ = weak.upgrade_in_event_loop(move |a| {
                if ready {
                    a.global::<Live>().invoke_to_tray();
                } else {
                    quit();
                }
            });
        });
        slint::CloseRequestResponse::KeepWindowShown
    });
}

/// Started straight into the tray: open the window after all if no icon has appeared.
pub(super) fn open_without_icon(app: &AppWindow, rt: &Handle) {
    let (weak, handle) = (app.as_weak(), rt.clone());
    slint::Timer::single_shot(Duration::from_secs(20), move || {
        if ICON.with(|icon| icon.borrow().is_none())
            && let Some(app) = weak.upgrade()
        {
            open(&app, &handle);
        }
    });
}
