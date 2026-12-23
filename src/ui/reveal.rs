//! How an answer comes to light. Models send words in uneven bursts; the reader gets them at an
//! even pace that never falls behind for more than a moment, and the newest words condense
//! instead of popping up. What was shown once is never animated again.
use super::*;
use slint::Model;
use std::time::Instant;

/// Letters per second when the model is slower than the reader.
const LEAST: f32 = 90.0;
/// In this many seconds the reader catches up with whatever has arrived.
const BEHIND: f32 = 0.30;

pub(super) const DONE: i32 = 0;
pub(super) const WAITS: i32 = 1;
pub(super) const WRITES: i32 = 2;
pub(super) const STOPPED: i32 = 3;
pub(super) const FAILED: i32 = 4;

struct Pen {
    full: String,
    /// Bytes of `full` that are shown, always at the end of a letter.
    shown: usize,
    /// Part of a letter that is owed.
    rest: f32,
    /// How it ended, once nothing more will come.
    end: Option<i32>,
    last: Instant,
    tick: u32,
    /// Turns since everything was shown.
    calm: usize,
    timer: slint::Timer,
}

thread_local! {
    static PEN: RefCell<Option<Pen>> = const { RefCell::new(None) };
}

/// The parts of an answer: settled paragraphs, and the last one in three depths.
#[derive(Debug, Default, PartialEq)]
struct Parts {
    body: String,
    draft: String,
    near: String,
    far: String,
}

/// Cuts at words only: half a word would jump to the next line when the rest of it arrives.
/// `calm` counts the last turns, in which the wave runs out of the finished text.
fn parts(shown: &str, tick: u32, calm: usize) -> Parts {
    let start = shown.rfind('\n').map_or(0, |i| i + 1);
    let paragraph = &shown[start..];
    let back = |text: &str, words: usize| {
        let mut end = text.trim_end().len();
        for _ in 0..words {
            end = text[..end].trim_end().rfind(' ').unwrap_or(0);
        }
        end
    };
    let cut = |words: usize| back(paragraph, words.saturating_sub(calm));
    let (first, second, last) = (cut(4), cut(2), cut(1));
    let phase = (tick % 13) as f32 / 14.0;
    Parts {
        body: shown[..start.saturating_sub(1)].into(),
        draft: paragraph[..first].into(),
        near: paragraph[first..second].into(),
        far: format!(
            "{}{}",
            &paragraph[second..last],
            crate::lang::scramble(&paragraph[last..], phase * 0.5, false)
        ),
    }
}

/// The end of the word that byte `at` stands in, or of the last whole one while more may come.
fn whole(full: &str, at: usize, finished: bool) -> usize {
    match full[at..].find([' ', '\n']) {
        Some(i) => at + i,
        None if finished => full.len(),
        None => full[..at].rfind([' ', '\n']).unwrap_or(0),
    }
}

impl Pen {
    /// Moves on by `dt` seconds; `true` when everything that will ever come is shown.
    fn step(&mut self, dt: f32) -> bool {
        self.tick = self.tick.wrapping_add(1);
        let left = self.full[self.shown..].chars().count() as f32;
        self.rest += (left / BEHIND).max(LEAST) * dt;
        let take = self.rest.floor();
        self.rest -= take;
        self.shown = self.full[self.shown..]
            .char_indices()
            .nth(take as usize)
            .map_or(self.full.len(), |(i, _)| self.shown + i);
        self.end.is_some() && self.shown == self.full.len()
    }
}

fn edit(app: &AppWindow, change: impl FnOnce(&mut Entry) -> bool) {
    let list = app.global::<Live>().get_messages();
    let Some(last) = list.row_count().checked_sub(1) else {
        return;
    };
    if let Some(mut row) = list.row_data(last).filter(|r| !r.user)
        && change(&mut row)
    {
        list.set_row_data(last, row);
    }
}

fn settle(app: &AppWindow, text: &str, state: i32) {
    edit(app, |row| {
        *row = Entry {
            user: false,
            body: text.into(),
            state,
            ..Default::default()
        };
        true
    });
}

/// Shows the rest of the answer at once: the next question is about to stand below it.
pub(super) fn finish(app: &AppWindow) {
    if let Some(pen) = PEN.with_borrow_mut(Option::take) {
        settle(app, &pen.full, pen.end.unwrap_or(DONE));
    }
}

fn turn(app: &AppWindow) {
    let ended = PEN.with_borrow_mut(|pen| {
        let pen = pen.as_mut()?;
        let now = Instant::now();
        let dt = (now - pen.last).as_secs_f32().min(0.1);
        pen.last = now;
        if pen.step(dt) {
            pen.calm += 1;
            if pen.calm > 4 {
                return pen.end.map(|end| (pen.full.clone(), end));
            }
        }
        let shown = &pen.full[..whole(&pen.full, pen.shown, pen.end.is_some())];
        if !shown.is_empty() {
            let p = parts(shown, pen.tick / 2, pen.calm);
            edit(app, |row| {
                // The same words need no new layout.
                if row.state == WRITES
                    && row.body == p.body.as_str()
                    && row.far == p.far.as_str()
                    && row.near == p.near.as_str()
                {
                    return false;
                }
                row.state = WRITES;
                if row.body != p.body.as_str() {
                    row.body = p.body.into();
                }
                row.draft = p.draft.into();
                row.near = p.near.into();
                row.far = p.far.into();
                true
            });
        }
        None
    });
    if let Some((text, end)) = ended {
        PEN.with_borrow_mut(Option::take);
        settle(app, &text, end);
        let stage = app.global::<Stage>();
        match end {
            DONE => stage.set_cheers(stage.get_cheers() + 1),
            FAILED => stage.set_winces(stage.get_winces() + 1),
            _ => {}
        }
    }
}

/// More of the answer has arrived: `text` is all of it so far.
pub(super) fn write(app: &AppWindow, text: String, end: Option<i32>) {
    if app.global::<Theme>().get_reduced_motion() {
        PEN.with_borrow_mut(Option::take);
        return settle(app, &text, end.unwrap_or(DONE));
    }
    let new = PEN.with_borrow_mut(|pen| {
        let new = pen.is_none();
        let pen = pen.get_or_insert_with(|| Pen {
            full: String::new(),
            shown: 0,
            rest: 0.0,
            end: None,
            last: Instant::now(),
            tick: 0,
            calm: 0,
            timer: slint::Timer::default(),
        });
        // Cleaning may change what was shown already; go on from where both agree.
        let agreed: usize = pen.full[..pen.shown]
            .chars()
            .zip(text.chars())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum();
        pen.shown = agreed;
        pen.full = text;
        pen.end = end;
        pen.calm = 0;
        new
    });
    if new {
        let weak = app.as_weak();
        let timer = slint::Timer::default();
        timer.start(
            slint::TimerMode::Repeated,
            Duration::from_millis(33),
            move || {
                if let Some(app) = weak.upgrade() {
                    turn(&app);
                }
            },
        );
        PEN.with_borrow_mut(|pen| {
            if let Some(pen) = pen {
                pen.timer = timer;
            }
        });
    }
}

/// The conversation was cleared: nothing is written into the next one.
pub(super) fn forget() {
    PEN.with_borrow_mut(Option::take);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depths_end_at_words() {
        let p = parts(
            "Первый абзац.\n\nНагрузка видна по датчикам прямо сейчас",
            0,
            0,
        );
        assert_eq!(p.body, "Первый абзац.\n");
        assert_eq!(p.draft, "Нагрузка видна");
        assert_eq!(p.near, " по датчикам");
        assert!(p.far.starts_with(" прямо "));
        assert_eq!(parts("Да", 0, 0).draft, "");
        assert_eq!(whole("раз два", "раз ".len() + 2, false), "раз".len());
        assert_eq!(whole("раз два", "раз ".len() + 2, true), "раз два".len());
    }

    #[test]
    fn a_long_answer_is_not_held_back() {
        let mut pen = Pen {
            full: "слово ".repeat(2000),
            shown: 0,
            rest: 0.0,
            end: Some(DONE),
            last: Instant::now(),
            tick: 0,
            calm: 0,
            timer: slint::Timer::default(),
        };
        let mut passed = 0.0;
        while !pen.step(0.016) {
            passed += 0.016;
            assert!(pen.full.is_char_boundary(pen.shown));
        }
        assert!(passed < 2.5, "12000 знаков за {passed} с");
    }
}
