//! Newest downloads and a look inside an archive. Both are read when asked for and forgotten
//! when the section is left.
use super::*;
use crate::actions::Linux;
use crate::automations::{archive, copy_text, downloads};
use crate::telemetry::format_size;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

fn show_recent(app: &AppWindow, found: Result<Vec<downloads::Recent>, String>) {
    let l = app.global::<Live>();
    l.set_recent_busy(false);
    let files = match found {
        Ok(files) => files,
        Err(e) => {
            l.invoke_close_recent();
            return toast(app, Err(e));
        }
    };
    let now = std::time::SystemTime::now();
    l.set_recent(model(files.into_iter().map(|f| {
        Fetched {
            note: format!(
                "{}, {}",
                format_size(f.size),
                downloads::age(f.modified, now)
            )
            .into(),
            archive: archive::offered(&f.path),
            name: f.name.into(),
            path: f.path.into(),
        }
    })));
}

/// What is worth saying before the archive is unpacked; empty when nothing is.
fn warning(l: &archive::Listing, packed: u64) -> String {
    let mut lines = Vec::new();
    if l.outside > 0 {
        lines.push(crate::tr!(
            "Путей за пределы папки: {}. Такой архив лучше не распаковывать",
            l.outside
        ));
    }
    let times = l.total / packed.max(1);
    if l.total > 1 << 30 && times >= 100 {
        lines.push(crate::tr!(
            "После распаковки станет больше в {} раз. Проверьте свободное место",
            times
        ));
    }
    lines.join("\n")
}

pub(super) fn show_listing(app: &AppWindow, found: &archive::Listing, packed: u64) {
    let l = app.global::<Live>();
    l.set_archive_busy(false);
    let (files, total) = (found.files, format_size(found.total));
    l.set_archive_note(
        if found.partial {
            crate::tr!("Прочитано только начало: файлов {}, {}", files, total)
        } else {
            crate::tr!("Файлов: {}, после распаковки {}", files, total)
        }
        .into(),
    );
    l.set_archive_warning(warning(found, packed).into());
    let hidden = (found.files + found.outside).saturating_sub(found.items.len() as u64);
    l.set_archive_more(if hidden > 0 && !found.items.is_empty() {
        crate::tr!("Показаны первые {}", found.items.len()).into()
    } else {
        "".into()
    });
    l.set_archive_rows(model(found.items.iter().map(|i| Packed {
        name: i.name.clone().into(),
        size: format_size(i.size).into(),
        outside: i.outside,
    })));
}

pub(super) fn wire(app: &AppWindow, rt: &Handle) {
    let l = app.global::<Live>();
    let (weak, handle) = (app.as_weak(), rt.clone());
    l.on_list_recent(move || {
        let w = weak.clone();
        handle.spawn(async move {
            let found = match downloads::folder(&Linux).await {
                Some(dir) => tokio::task::spawn_blocking(move || {
                    downloads::recent(&dir)
                        .map_err(|_| crate::tr!("Папка недоступна: {}", dir.display()))
                })
                .await
                .unwrap_or_else(|e| Err(e.to_string())),
                None => Err(crate::lang::t("Не найден каталог загрузок").into()),
            };
            let _ = w.upgrade_in_event_loop(move |a| {
                // The section may have been left meanwhile.
                if a.global::<Live>().get_recent_open() {
                    show_recent(&a, found);
                }
            });
        });
    });

    let (weak, handle) = (app.as_weak(), rt.clone());
    l.on_copy_path(move |path| {
        let w = weak.clone();
        handle.spawn(async move {
            let done = copy_text(&path, false)
                .await
                .map(|()| crate::lang::t("Путь скопирован").into());
            let _ = w.upgrade_in_event_loop(move |a| toast(&a, done));
        });
    });

    // Raised when the listing on screen is no longer wanted.
    let running = Rc::new(RefCell::new(Arc::new(AtomicBool::new(false))));
    let current = running.clone();
    l.on_drop_archive(move || current.borrow().store(true, Ordering::Relaxed));
    let (weak, handle) = (app.as_weak(), rt.clone());
    l.on_read_archive(move |path| {
        let stop = Arc::new(AtomicBool::new(false));
        running.borrow().store(true, Ordering::Relaxed);
        *running.borrow_mut() = stop.clone();
        let (w, path) = (weak.clone(), PathBuf::from(path.as_str()));
        handle.spawn(async move {
            let flag = stop.clone();
            let found = tokio::task::spawn_blocking(move || {
                let packed = std::fs::metadata(&path).map_or(0, |m| m.len());
                archive::list(&path, &flag).map(|l| (l, packed))
            })
            .await;
            let _ = w.upgrade_in_event_loop(move |a| {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                match found {
                    Ok(Ok((listing, packed))) => show_listing(&a, &listing, packed),
                    Ok(Err(e)) => {
                        a.global::<Live>().invoke_close_archive();
                        toast(&a, Err(e.to_string()));
                    }
                    Err(e) => {
                        a.global::<Live>().invoke_close_archive();
                        toast(&a, Err(e.to_string()));
                    }
                }
            });
        });
    });

    let (weak, handle) = (app.as_weak(), rt.clone());
    l.on_pick_archive(move || {
        let w = weak.clone();
        handle.spawn(async move {
            let picked = crate::converter::picker().await;
            let _ = w.upgrade_in_event_loop(move |a| match picked {
                Ok(Some(file)) => {
                    let name = Path::new(&file)
                        .file_name()
                        .map(|n| archive::readable(&n.to_string_lossy()))
                        .unwrap_or_default();
                    a.global::<Live>()
                        .invoke_look_inside(file.into(), name.into(), true);
                }
                Ok(None) => {}
                Err(e) => toast(&a, Err(e)),
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warnings_are_rare_and_to_the_point() {
        let mut l = archive::Listing {
            files: 3,
            total: 900 << 20,
            ..Default::default()
        };
        assert_eq!(warning(&l, 1000), "", "меньше гигабайта поместится всегда");
        l.total = 5 << 30;
        assert_eq!(warning(&l, 1 << 30), "");
        assert!(warning(&l, 1 << 20).contains("5120 раз"));
        l.outside = 2;
        assert_eq!(warning(&l, 0).lines().count(), 2);
    }
}
