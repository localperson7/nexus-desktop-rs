//! How the matter moves: critically damped springs and shape changes that can be interrupted.

/// Follows its goal with mass and without overshoot.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Spring {
    pub at: f32,
    pub goal: f32,
    speed: f32,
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
        if (self.at - self.goal).abs() < 1e-4 && self.speed.abs() < 1e-3 {
            self.jump(self.goal);
        }
    }

    pub fn moving(&self) -> bool {
        self.at != self.goal || self.speed != 0.0
    }
}

/// The passage from one form to another. There is no queue: a new request bends the running one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Morph {
    pub from: i32,
    pub to: i32,
    /// 0 is `from`, 1 is `to`.
    pub part: f32,
}

impl Morph {
    pub fn new(form: i32) -> Self {
        Self {
            from: form,
            to: form,
            part: 1.0,
        }
    }

    /// Returns `true` when the live values of the two forms have changed places.
    pub fn go(&mut self, form: i32) -> bool {
        if form == self.to {
            return false;
        }
        if form == self.from && self.part < 1.0 {
            // Turned back half-way: the same path in the other direction.
            std::mem::swap(&mut self.from, &mut self.to);
            self.part = 1.0 - self.part;
            return true;
        }
        if self.part >= 0.5 {
            self.from = self.to;
            self.to = form;
            self.part = if self.part >= 1.0 {
                0.0
            } else {
                1.0 - self.part
            };
            return true;
        }
        self.to = form;
        false
    }

    pub fn step(&mut self, seconds: f32, dt: f32) {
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
    fn morph_turns_back_and_never_queues() {
        let mut m = Morph::new(0);
        m.go(3);
        m.step(1.0, 0.25);
        assert_eq!((m.from, m.to, m.part), (0, 3, 0.25));
        m.go(0);
        assert_eq!((m.from, m.to, m.part), (3, 0, 0.75));
        m.step(1.0, 0.5);
        assert!(!m.moving());

        // Rushing through the sections ends in the last one, whatever was asked in between.
        for form in [1, 2, 5, 7] {
            m.go(form);
            m.step(1.0, 0.1);
        }
        assert_eq!(m.to, 7);
        m.step(1.0, 1.0);
        assert_eq!((m.to, m.part), (7, 1.0));
    }
}
