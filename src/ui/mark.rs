//! The Untitled mark: ferrofluid brackets around an empty middle.
//!
//! Geometry lives in a 100 × 100 box and matches the one in the other programs of the series.
//! `brackets` hands out path steps, `Pulse` keeps what moves the spikes, `Living` ties them to the
//! window.
use slint::ComponentHandle;
use std::time::{Duration, Instant};

type P = (f64, f64);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Move(P),
    Line(P),
    /// A quadratic curve: control point, end point.
    Quad(P, P),
    Close,
}

/// Time for the breath, a pointer in mark units, and a burst that decays after a click.
#[derive(Clone, Debug)]
pub struct Pulse {
    time: f64,
    burst: f64,
    near: f64,
    at: P,
    /// Extra restlessness from outside, 0 to 1: work in progress, a voice.
    pub drive: f64,
}
impl Default for Pulse {
    fn default() -> Self {
        Self {
            time: 0.,
            burst: 0.,
            near: 0.,
            at: (50., 50.),
            drive: 0.,
        }
    }
}
impl Pulse {
    pub fn hit(&mut self) {
        self.burst = 1.;
    }
    /// Advances by `dt` seconds towards the pointer, if there is one. `false` means that only the
    /// breath is left, so a caller that does not want it may stop the clock.
    pub fn step(&mut self, dt: f64, pointer: Option<P>) -> bool {
        let dt = dt.clamp(0., 0.05);
        self.time += dt;
        self.burst *= (-dt * 5.2).exp();
        if self.burst < 0.004 {
            self.burst = 0.;
        }
        if let Some(p) = pointer {
            let k = 1. - (-dt * 14.).exp();
            self.at.0 += (p.0 - self.at.0) * k;
            self.at.1 += (p.1 - self.at.1) * k;
        }
        let goal = if pointer.is_some() { 1. } else { 0. };
        self.near += (goal - self.near) * (1. - (-dt * 9.).exp());
        if goal == 0. && self.near < 0.004 {
            self.near = 0.;
        }
        self.restless()
    }
    fn restless(&self) -> bool {
        self.burst > 0. || self.near > 0. || self.drive > 0.
    }
    fn reach(&self, c: P, seed: f64) -> f64 {
        let mut k = 1.;
        if self.time > 0. {
            k += 0.085 * (self.time * 1.7 + seed * 1.9).sin()
                + 0.045 * (self.time * 2.9 + seed * 4.1).sin();
        }
        if self.near > 0. {
            let far = (c.0 - self.at.0).powi(2) + (c.1 - self.at.1).powi(2);
            k += self.near * 0.62 * (-far / 620.).exp();
        }
        if self.drive > 0. {
            k += self.drive * (0.28 + 0.26 * (self.time * 7.5 + seed * 2.7).sin());
        }
        k + self.burst * (0.55 + 0.3 * (seed * 2.3 + self.time * 24.).sin())
    }
}

/// Position along the outer contour, half width, length, tilt in degrees.
type Spike = (f64, f64, f64, f64);
const FULL: [Spike; 17] = [
    (4.6, 2.6, 1.6, 0.),
    (10., 2.8, 4.4, 4.),
    (17., 3.6, 8.2, -4.),
    (22., 4., 11.2, 0.),
    (29., 3.2, 9.6, 10.),
    (35.2, 2.7, 3., 0.),
    (40.6, 3., 12.2, 3.),
    (46.6, 2.6, 2.6, 0.),
    (52., 2.6, 3.4, 0.),
    (57.4, 2.6, 2.6, 0.),
    (63.4, 3., 12.2, -3.),
    (68.8, 2.7, 3., 0.),
    (75., 3.2, 9.6, -10.),
    (82., 4., 11.2, 0.),
    (87., 3.6, 8.2, 4.),
    (94., 2.8, 4.4, -4.),
    (99.4, 2.6, 1.6, 0.),
];
/// Fewer and bolder spikes that survive below 44 pixels.
const COMPACT: [Spike; 6] = [
    (12., 4.4, 6.2, 0.),
    (22., 5.4, 11.5, 0.),
    (37.5, 5.2, 11., 0.),
    (66.5, 5.2, 11., 0.),
    (82., 5.4, 11.5, 0.),
    (92., 4.4, 6.2, 0.),
];
const BODY: [P; 8] = [
    (39., 20.),
    (17., 20.),
    (17., 80.),
    (39., 80.),
    (39., 71.5),
    (25., 71.5),
    (25., 28.5),
    (39., 28.5),
];

fn contour(s: f64) -> P {
    if s <= 22. {
        (39. - s, 20.)
    } else if s <= 82. {
        (17., s - 2.)
    } else {
        (s - 65., 80.)
    }
}
fn normal(s: f64) -> f64 {
    if s == 22. {
        -135.
    } else if s == 82. {
        135.
    } else if s < 22. {
        -90.
    } else if s < 82. {
        180.
    } else {
        90.
    }
}

struct Thorn {
    from: P,
    base: P,
    to: P,
    degrees: f64,
    length: f64,
    round: f64,
    sink: f64,
}
fn thorn(t: Thorn, out: &mut impl FnMut(Step)) {
    let (a, c, b) = (t.from, t.base, t.to);
    let (dy, dx) = t.degrees.to_radians().sin_cos();
    let (mut px, mut py) = (-dy, dx);
    if (a.0 - b.0) * px + (a.1 - b.1) * py < 0. {
        (px, py) = (-px, -py);
    }
    let len = t.length;
    let knee = |p: P| {
        (
            p.0 * 0.42 + c.0 * 0.58 + dx * len * 0.3,
            p.1 * 0.42 + c.1 * 0.58 + dy * len * 0.3,
        )
    };
    let tip = (c.0 + dx * len, c.1 + dy * len);
    let r = t.round.min(len * 0.18);
    out(Step::Move(a));
    out(Step::Quad(
        knee(a),
        (tip.0 + px * r - dx * r, tip.1 + py * r - dy * r),
    ));
    out(Step::Quad(
        tip,
        (tip.0 - px * r - dx * r, tip.1 - py * r - dy * r),
    ));
    out(Step::Quad(knee(b), b));
    out(Step::Line((c.0 - dx * t.sink, c.1 - dy * t.sink)));
    out(Step::Close);
}

/// The brackets. Fill with the non-zero winding rule.
pub fn brackets(pulse: &Pulse, compact: bool, out: &mut impl FnMut(Step)) {
    let table: &[Spike] = if compact { &COMPACT } else { &FULL };
    for right in [false, true] {
        let flip = |p: P| if right { (100. - p.0, p.1) } else { p };
        out(Step::Move(flip(BODY[0])));
        for p in &BODY[1..] {
            out(Step::Line(flip(*p)));
        }
        out(Step::Close);
        for (i, (s, w, len, tilt)) in table.iter().enumerate() {
            let c = flip(contour(*s));
            let degrees = normal(*s) + tilt;
            let seed = i as f64 + if right { 7.3 } else { 0. };
            // Mirrored thorns run the other way round; one direction per side keeps the fill whole.
            let (from, to) = (flip(contour(s - w)), flip(contour(s + w)));
            thorn(
                Thorn {
                    from,
                    base: c,
                    to,
                    degrees: if right { 180. - degrees } else { degrees },
                    length: len * pulse.reach(c, seed),
                    round: 0.55,
                    sink: 0.,
                },
                out,
            );
        }
    }
}

/// The path of the brackets for a `Path` element.
fn path(pulse: &Pulse, compact: bool) -> String {
    use std::fmt::Write;
    let mut d = String::with_capacity(2600);
    brackets(pulse, compact, &mut |step| {
        let _ = match step {
            Step::Move((x, y)) => write!(d, "M{x:.2} {y:.2} "),
            Step::Line((x, y)) => write!(d, "L{x:.2} {y:.2} "),
            Step::Quad((a, b), (x, y)) => write!(d, "Q{a:.2} {b:.2} {x:.2} {y:.2} "),
            Step::Close => write!(d, "Z "),
        };
    });
    d
}

/// Gives the interface the resting mark; it stays that way where nothing is animated.
pub fn rest(app: &super::AppWindow) {
    app.global::<super::Stage>()
        .set_mark(path(&Pulse::default(), true).into());
}

/// The mark in the header, moved along with the pictures of the matter.
pub struct Living {
    pulse: Pulse,
    last: Instant,
    hits: i32,
    still: bool,
}
impl Living {
    /// Close to sixty pictures a second, whatever the display does.
    pub const STEP: Duration = Duration::from_millis(16);

    pub fn new() -> Self {
        Self {
            pulse: Pulse::default(),
            last: Instant::now(),
            hits: 0,
            still: false,
        }
    }

    /// Returns whether the mark wants another picture even if the matter rests.
    pub fn follow(&mut self, app: &super::AppWindow) -> bool {
        let stage = app.global::<super::Stage>();
        let hits = std::mem::replace(&mut self.hits, stage.get_mark_hits());
        if app.global::<super::Theme>().get_reduced_motion() {
            if !std::mem::replace(&mut self.still, true) {
                self.pulse = Pulse::default();
                rest(app);
            }
            return false;
        }
        self.still = false;
        let now = Instant::now();
        let since = now - self.last;
        if hits != self.hits {
            self.pulse.hit();
        } else if since < Self::STEP.mul_f32(0.75) {
            return self.pulse.restless();
        }
        self.last = now;
        let size = f64::from(stage.get_mark_size()).max(1.);
        let unit = 100. / size;
        let at = (
            f64::from(stage.get_pointer_x() - stage.get_mark_x()) * unit,
            f64::from(stage.get_pointer_y() - stage.get_mark_y()) * unit,
        );
        // Farther away the brackets do not feel the hand.
        let near = |v: f64| (-60. ..=160.).contains(&v);
        let pointer = (stage.get_pointer_in() && near(at.0) && near(at.1)).then_some(at);
        let live = app.global::<super::Live>();
        self.pulse.drive = if live.get_working() || live.get_busy() {
            0.7
        } else {
            0.
        };
        self.pulse.step(since.as_secs_f64(), pointer);
        let compact = size * f64::from(app.window().scale_factor()) < 44.;
        stage.set_mark(path(&self.pulse, compact).into());
        self.pulse.restless()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stays_in_its_box_at_rest() {
        for compact in [false, true] {
            brackets(&Pulse::default(), compact, &mut |s| {
                if let Step::Move(p) | Step::Line(p) | Step::Quad(_, p) = s {
                    assert!((0. ..=100.).contains(&p.0) && (0. ..=100.).contains(&p.1));
                }
            });
        }
    }
    #[test]
    fn breathes_reaches_and_calms_down() {
        let mut p = Pulse::default();
        p.step(0.016, None);
        assert_ne!(path(&p, true), path(&Pulse::default(), true));
        p.hit();
        assert!(p.step(0.016, Some((10., 50.))));
        let calm = (0..600).take_while(|_| p.step(1. / 60., None)).count();
        assert!(calm < 200, "still restless after {calm} frames");
    }
}
