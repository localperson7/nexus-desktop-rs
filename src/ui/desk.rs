//! The mixing desk: one strip for every program that plays, and its single sounds beside it when
//! the user wants to see them. Strips come and go one by one, so nobody loses sight of the rest.
use super::*;
use crate::audio::Sound;
use slint::Model;
use std::collections::HashSet;

/// How long a silent strip needs to leave the desk.
const LEAVING: Duration = Duration::from_millis(480);

#[derive(Default)]
struct Desk {
    open: HashSet<String>,
    sounds: Vec<Sound>,
}

thread_local! {
    static DESK: RefCell<Desk> = RefCell::default();
}

/// Strips in the order in which the programs started to play.
fn voices(sounds: &[Sound], open: &HashSet<String>) -> Vec<Voice> {
    let mut programs: Vec<&str> = Vec::new();
    for s in sounds {
        if !programs.contains(&s.program.as_str()) {
            programs.push(&s.program);
        }
    }
    let mut out = Vec::new();
    for name in programs {
        let parts: Vec<_> = sounds.iter().filter(|s| s.program == name).collect();
        let open = parts.len() > 1 && open.contains(name);
        let alone = parts.len() == 1;
        out.push(Voice {
            id: if alone { parts[0].id } else { -1 },
            name: name.into(),
            note: if alone {
                parts[0].title.as_str().into()
            } else {
                "".into()
            },
            volume: parts.iter().map(|s| s.volume).max().unwrap_or(0),
            muted: parts.iter().all(|s| s.muted),
            many: parts.len() as i32,
            open,
            part: false,
            gone: false,
        });
        if open {
            out.extend(parts.iter().enumerate().map(|(i, s)| Voice {
                id: s.id,
                name: name.into(),
                note: if s.title.is_empty() {
                    crate::tr!("Звук {}", i + 1).into()
                } else {
                    s.title.as_str().into()
                },
                volume: s.volume,
                muted: s.muted,
                many: 1,
                open: false,
                part: true,
                gone: false,
            }));
        }
    }
    out
}

fn same(a: &Voice, b: &Voice) -> bool {
    a.name == b.name && a.part == b.part && (!a.part || a.id == b.id)
}

/// Brings the rows to the wanted ones with the fewest changes. Returns whether some are leaving.
fn sync(rows: &VecModel<Voice>, wanted: Vec<Voice>) -> bool {
    let mut leaving = false;
    for i in 0..rows.row_count() {
        let mut row = rows.row_data(i).unwrap_or_default();
        if !wanted.iter().any(|w| same(w, &row)) {
            leaving = true;
            if !row.gone {
                row.gone = true;
                rows.set_row_data(i, row);
            }
        }
    }
    let mut at = 0;
    for w in wanted {
        let found = (0..rows.row_count()).find(|i| rows.row_data(*i).is_some_and(|r| same(&r, &w)));
        match found {
            Some(i) if i >= at => {
                if rows.row_data(i).as_ref() != Some(&w) {
                    rows.set_row_data(i, w);
                }
                at = i + 1;
            }
            found => {
                if let Some(i) = found {
                    rows.remove(i);
                    at -= 1;
                }
                rows.insert(at, w);
                at += 1;
            }
        }
    }
    leaving
}

fn refresh(app: &AppWindow) {
    let l = app.global::<Live>();
    if l.get_voices()
        .as_any()
        .downcast_ref::<VecModel<Voice>>()
        .is_none()
    {
        l.set_voices(model([]));
    }
    let wanted = DESK.with_borrow(|d| voices(&d.sounds, &d.open));
    let list = l.get_voices();
    let Some(rows) = list.as_any().downcast_ref::<VecModel<Voice>>() else {
        return;
    };
    if sync(rows, wanted) {
        let weak = app.as_weak();
        slint::Timer::single_shot(LEAVING, move || {
            let Some(app) = weak.upgrade() else { return };
            let list = app.global::<Live>().get_voices();
            if let Some(rows) = list.as_any().downcast_ref::<VecModel<Voice>>() {
                for i in (0..rows.row_count()).rev() {
                    if rows.row_data(i).is_some_and(|r| r.gone) {
                        rows.remove(i);
                    }
                }
            }
        });
    }
}

pub(super) fn show(app: &AppWindow, sounds: Vec<Sound>) {
    DESK.with_borrow_mut(|d| d.sounds = sounds);
    refresh(app);
}

/// Shows the sounds of a program one by one, or together again.
pub(super) fn unfold(app: &AppWindow, name: &str) {
    DESK.with_borrow_mut(|d| {
        if !d.open.remove(name) {
            d.open.insert(name.into());
        }
    });
    refresh(app);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sound(id: i32, program: &str, title: &str, volume: i32) -> Sound {
        Sound {
            id,
            program: program.into(),
            title: title.into(),
            volume,
            muted: false,
        }
    }

    fn names(rows: &VecModel<Voice>) -> Vec<String> {
        rows.iter()
            .map(|v| format!("{}{}{}", v.name, v.note, if v.gone { "-" } else { "" }))
            .collect()
    }

    #[test]
    fn sounds_of_one_program_share_a_strip() {
        let all = [
            sound(1, "Браузер", "Видео", 40),
            sound(2, "Плеер", "", 70),
            sound(3, "Браузер", "", 90),
        ];
        let closed = voices(&all, &HashSet::new());
        assert_eq!(closed.len(), 2);
        assert_eq!(
            (closed[0].id, closed[0].many, closed[0].volume),
            (-1, 2, 90)
        );
        assert_eq!((closed[1].id, closed[1].many), (2, 1));
        let open = voices(&all, &HashSet::from(["Браузер".to_string()]));
        assert_eq!(open.iter().filter(|v| v.part).count(), 2);
        assert_eq!(open[2].note, "Звук 2");
    }

    #[test]
    fn strips_change_one_by_one() {
        let open = HashSet::new();
        let rows = VecModel::<Voice>::default();
        let list = |ids: &[i32]| {
            let all: Vec<_> = ids
                .iter()
                .map(|i| sound(*i, &format!("п{i}"), "", 50))
                .collect();
            voices(&all, &open)
        };
        assert!(!sync(&rows, list(&[1, 2, 3])));
        assert!(sync(&rows, list(&[1, 3, 4])));
        assert_eq!(names(&rows), ["п1", "п2-", "п3", "п4"]);
        // It came back before it was gone.
        assert!(!sync(&rows, list(&[1, 2, 3, 4])));
        assert_eq!(names(&rows), ["п1", "п2", "п3", "п4"]);
        assert!(!sync(&rows, list(&[4, 1, 2, 3])));
        assert_eq!(names(&rows), ["п4", "п1", "п2", "п3"]);
    }
}
