//! How the matter moves: critically damped springs and shape changes that can be interrupted.

/// Follows its goal with mass and without overshoot.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Spring {
    pub at: f32,
    pub goal: f32,
    pub speed: f32,
}

impl Spring {
    pub fn new(at: f32) -> Self {
        Self {
            at,
            goal: at,
            speed: 0.0,
        }
    }

    pub fn jump(&mut self, to: f32) {
        *self = Self::new(to);
    }

    /// `rate` is how eagerly the goal is followed, in 1/s: most of the way takes about 4 / rate.
    pub fn step(&mut self, rate: f32, dt: f32) {
        // Exact solution of the critically damped spring, stable for any frame time.
        let off = self.at - self.goal;
        let pull = self.speed + rate * off;
        let fade = (-rate * dt).exp();
        self.at = self.goal + (off + pull * dt) * fade;
        self.speed = (self.speed - rate * pull * dt) * fade;
        if (self.at - self.goal).abs() < 5e-4 && self.speed.abs() < 5e-3 {
            self.jump(self.goal);
        }
    }

    pub fn moving(&self) -> bool {
        self.at != self.goal || self.speed != 0.0
    }
}

/// Follows its goal with mass and swings past it, like skin that was pulled and let go.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Jelly {
    pub at: f32,
    pub goal: f32,
    pub speed: f32,
}

impl Jelly {
    /// `rate` is the pace of the swing in 1/s, `damping` 1 stops it without any.
    pub fn step(&mut self, rate: f32, damping: f32, dt: f32) {
        let parts = (dt / 0.004).ceil().max(1.0);
        let part = dt / parts;
        for _ in 0..parts as usize {
            let pull = rate * rate * (self.goal - self.at) - 2.0 * damping * rate * self.speed;
            self.speed += pull * part;
            self.at += self.speed * part;
        }
        if (self.at - self.goal).abs() < 1e-3 && self.speed.abs() < 8e-3 {
            self.at = self.goal;
            self.speed = 0.0;
        }
    }

    pub fn moving(&self) -> bool {
        self.at != self.goal || self.speed != 0.0
    }
}

/// Drops that left the body. They fly on with the speed they were given, then the magnet draws
/// them home and the body takes them back.
#[derive(Debug, Default)]
pub struct Drops(Vec<Loose>);

#[derive(Debug, Clone, Copy)]
struct Loose {
    at: [f32; 3],
    speed: [f32; 3],
    home: [f32; 3],
    size: f32,
    age: f32,
}

impl Drops {
    pub const MOST: usize = 10;

    /// A full sky takes no new drop: the ones in flight must not vanish.
    pub fn throw(&mut self, at: [f32; 3], speed: [f32; 3], home: [f32; 3], size: f32) {
        if self.0.len() < Self::MOST {
            self.0.push(Loose {
                at,
                speed,
                home,
                size,
                age: 0.0,
            });
        }
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn flying(&self) -> usize {
        self.0.len()
    }

    pub fn step(&mut self, dt: f32) {
        for d in &mut self.0 {
            d.age += dt;
            // The magnet wins slowly over the first push.
            let magnet = 26.0 * ((d.age - 0.18) / 0.9).clamp(0.0, 1.0);
            let calm = (-(1.5 + magnet * 0.12) * dt).exp();
            let mut far = 0.0;
            for i in 0..3 {
                let way = d.home[i] - d.at[i];
                far += way * way;
                d.speed[i] = (d.speed[i] + way * magnet * dt) * calm;
                d.at[i] += d.speed[i] * dt;
            }
            if (d.age > 0.5 && far < 0.07) || d.age > 3.5 {
                d.size -= 0.16 * dt;
            }
        }
        self.0.retain(|d| d.size > 0.006);
    }

    pub fn places(&self) -> [[f32; 4]; Self::MOST] {
        let mut all = [[0.0; 4]; Self::MOST];
        for (to, d) in all.iter_mut().zip(&self.0) {
            // A drop is born small: it is drawn out of the skin, not put on it.
            let size = d.size * (d.age / 0.09).min(1.0);
            *to = [d.at[0], d.at[1], d.at[2], size];
        }
        all
    }
}

/// The passage from one form to another. There is no queue: a new request bends the running one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Morph {
    pub from: i32,
    pub to: i32,
    /// 0 is `from`, 1 is `to`.
    pub part: f32,
    /// Another form is waiting.
    hurry: bool,
}

impl Morph {
    pub fn new(form: i32) -> Self {
        Self {
            from: form,
            to: form,
            part: 1.0,
            hurry: false,
        }
    }

    /// Returns `true` when the live values of the two forms have to change places. A third form
    /// has to wait until the running passage has hurried to its end, or the shape would jump.
    pub fn go(&mut self, form: i32) -> bool {
        self.hurry = false;
        if form == self.to {
            return false;
        }
        if self.moving() {
            if form == self.from {
                // Turned back half-way: the same path in the other direction.
                std::mem::swap(&mut self.from, &mut self.to);
                self.part = 1.0 - self.part;
                return true;
            }
            self.hurry = true;
            // Hardly begun, it goes back the short way instead of showing a form nobody wants.
            if self.part < 0.5 {
                std::mem::swap(&mut self.from, &mut self.to);
                self.part = 1.0 - self.part;
                return true;
            }
            return false;
        }
        self.from = self.to;
        self.to = form;
        self.part = 0.0;
        true
    }

    pub fn step(&mut self, seconds: f32, dt: f32) {
        let seconds = if self.hurry { 0.16 } else { seconds };
        self.part = (self.part + dt / seconds.max(1e-3)).min(1.0);
    }

    pub fn moving(&self) -> bool {
        self.part < 1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_arrives_without_overshoot() {
        for dt in [0.004, 0.016, 0.05, 0.5] {
            let mut s = Spring::new(0.0);
            s.goal = 1.0;
            let mut top: f32 = 0.0;
            for _ in 0..(4.0 / dt) as usize {
                s.step(8.0, dt);
                top = top.max(s.at);
            }
            assert!(!s.moving() && s.at == 1.0, "dt {dt}: {s:?}");
            assert!(top <= 1.0, "dt {dt}: {top}");
        }
    }

    #[test]
    fn jelly_swings_past_its_goal_and_comes_to_rest() {
        for dt in [0.004, 0.006, 0.016, 0.05] {
            let mut j = Jelly {
                at: 0.6,
                ..Jelly::default()
            };
            let mut low: f32 = 0.0;
            for _ in 0..(5.0 / dt) as usize {
                j.step(13.0, 0.3, dt);
                low = low.min(j.at);
            }
            assert!(low < -0.1 && low > -0.6, "dt {dt}: {low}");
            assert!(!j.moving(), "dt {dt}: {j:?}");
        }
    }

    #[test]
    fn every_drop_comes_home() {
        let mut drops = Drops::default();
        for i in 0..40 {
            let way = i as f32;
            drops.throw(
                [0.5, 0.2, 0.0],
                [3.0 * way.cos(), 3.0 * way.sin(), 0.2],
                [0.1, 0.0, 0.0],
                0.05,
            );
        }
        assert_eq!(drops.flying(), Drops::MOST);
        for _ in 0..1000 {
            drops.step(0.006);
            assert!(drops.places().iter().flatten().all(|v| v.abs() < 4.0));
        }
        assert_eq!(drops.flying(), 0);
    }

    #[test]
    fn morph_turns_back_and_never_queues() {
        let mut m = Morph::new(0);
        m.go(3);
        m.step(1.0, 0.25);
        assert_eq!((m.from, m.to, m.part), (0, 3, 0.25));
        m.go(0);
        assert_eq!((m.from, m.to, m.part), (3, 0, 0.75));
        m.step(1.0, 0.5);
        assert!(!m.moving());

        // Rushing through the sections: every frame asks for the latest one. The shape only ever
        // changes at the end of a passage, and the last request wins.
        for form in [1, 2, 5, 7] {
            for _ in 0..3 {
                let before = m;
                m.go(form);
                assert!(m.to == before.to || !before.moving() || m.to == before.from);
                m.step(1.0, 0.016);
            }
        }
        for _ in 0..90 {
            m.go(7);
            m.step(1.0, 0.016);
        }
        assert_eq!((m.to, m.part), (7, 1.0));
    }
}
