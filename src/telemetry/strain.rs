//! Load that lasts. A compiler or a page opening takes everything for a moment and is nobody's
//! business; a minute at the limit is worth a quiet word.
use std::time::{Duration, Instant};

/// How long the average has to stay at the limit before anything is said. From rest it takes the
/// average some twenty seconds more to get there.
const HOLD: Duration = Duration::from_secs(60);
/// Averaging time: a dip of a second does not start the minute anew, a lone peak does not count.
const SMOOTH: f32 = 10.0;
/// Readings further apart than this say nothing about the time between them.
const GAP: Duration = Duration::from_secs(15);
/// The word goes away only when the load has really dropped, percent.
const SLACK: f32 = 10.0;

/// The numbers are the ones the interface knows, see `Live.strain`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Cpu = 1,
    Gpu = 2,
    Ram = 3,
}

struct Gauge {
    part: Part,
    limit: f32,
    mean: Option<f32>,
    since: Option<Instant>,
    lasting: bool,
}

impl Gauge {
    fn new(part: Part, limit: f32) -> Self {
        Self {
            part,
            limit,
            mean: None,
            since: None,
            lasting: false,
        }
    }

    fn read(&mut self, value: Option<f32>, passed: Duration, now: Instant) {
        let Some(value) = value.filter(|v| v.is_finite()) else {
            *self = Self::new(self.part, self.limit);
            return;
        };
        let share = 1.0 - (-passed.as_secs_f32() / SMOOTH).exp();
        let mean = self.mean.map_or(value, |m| m + (value - m) * share);
        self.mean = Some(mean);
        if mean >= self.limit {
            let since = *self.since.get_or_insert(now);
            self.lasting |= now.duration_since(since) >= HOLD;
        } else if !self.lasting || mean < self.limit - SLACK {
            self.since = None;
            self.lasting = false;
        }
    }
}

pub struct Strain {
    gauges: [Gauge; 3],
    last: Option<Instant>,
    said: Option<Part>,
}

impl Default for Strain {
    fn default() -> Self {
        Self {
            gauges: [
                Gauge::new(Part::Cpu, 90.0),
                Gauge::new(Part::Gpu, 95.0),
                Gauge::new(Part::Ram, 92.0),
            ],
            last: None,
            said: None,
        }
    }
}

impl Strain {
    /// Takes one reading of the processor, the graphics card and the memory, in percent, and
    /// names the part that has been at its limit for long. A part once named stays named while
    /// its load lasts.
    pub fn read(&mut self, values: [Option<f32>; 3], now: Instant) -> Option<Part> {
        let passed = self.last.map_or(Duration::ZERO, |l| now.duration_since(l));
        if passed > GAP {
            *self = Self::default();
        }
        self.last = Some(now);
        for (gauge, value) in self.gauges.iter_mut().zip(values) {
            gauge.read(value, passed, now);
        }
        let mut lasting = self.gauges.iter().filter(|g| g.lasting).map(|g| g.part);
        self.said = match self.said {
            Some(part) if lasting.clone().any(|p| p == part) => Some(part),
            _ => lasting.next(),
        };
        self.said
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feeds one reading a second and returns the seconds at which the answer changed.
    fn run(strain: &mut Strain, from: Instant, load: &[[f32; 3]]) -> Vec<(usize, Option<Part>)> {
        let mut said = None;
        let mut changes = Vec::new();
        for (second, values) in load.iter().enumerate() {
            let now = from + Duration::from_secs(second as u64);
            let next = strain.read(values.map(Some), now);
            if next != said {
                changes.push((second, next));
                said = next;
            }
        }
        changes
    }

    #[test]
    fn a_peak_is_not_a_load() {
        let start = Instant::now();
        let mut load = vec![[10.0, 5.0, 40.0]; 30];
        load.extend(vec![[100.0, 100.0, 40.0]; 45]);
        load.extend(vec![[10.0, 5.0, 40.0]; 60]);
        assert!(run(&mut Strain::default(), start, &load).is_empty());
        // Peaks that come back every few seconds are not one long load either.
        let pulse: Vec<_> = (0..300)
            .map(|s| [if s % 6 < 3 { 100.0 } else { 15.0 }, 0.0, 40.0])
            .collect();
        assert!(run(&mut Strain::default(), start, &pulse).is_empty());
    }

    #[test]
    fn a_minute_at_the_limit_is_named_once_and_let_go() {
        let start = Instant::now();
        let mut load = vec![[99.0, 20.0, 40.0]; 90];
        // One dip of a second changes nothing, neither before the word nor after it.
        load[30][0] = 30.0;
        load[80][0] = 30.0;
        load.extend(vec![[84.0, 20.0, 40.0]; 30]);
        load.extend(vec![[20.0, 20.0, 40.0]; 30]);
        let changes = run(&mut Strain::default(), start, &load);
        assert_eq!(changes.len(), 2, "{changes:?}");
        assert_eq!(changes[0], (60, Some(Part::Cpu)));
        assert!(changes[1].0 >= 120 && changes[1].0 < 125 && changes[1].1.is_none());
    }

    #[test]
    fn from_rest_the_average_needs_its_time_too() {
        let mut load = vec![[5.0, 5.0, 40.0]; 30];
        load.extend(vec![[100.0, 5.0, 40.0]; 100]);
        let changes = run(&mut Strain::default(), Instant::now(), &load);
        let waited = changes[0].0 - 30;
        assert!((75..90).contains(&waited), "{waited}");
    }

    #[test]
    fn the_named_part_stays_until_its_own_load_ends() {
        let start = Instant::now();
        let mut load = vec![[10.0, 10.0, 97.0]; 70];
        load.extend(vec![[100.0, 10.0, 97.0]; 90]);
        load.extend(vec![[100.0, 10.0, 50.0]; 30]);
        let named: Vec<_> = run(&mut Strain::default(), start, &load)
            .into_iter()
            .map(|c| c.1)
            .collect();
        assert_eq!(named, [Some(Part::Ram), Some(Part::Cpu)]);
    }

    #[test]
    fn silence_and_sleep_start_the_minute_anew() {
        let start = Instant::now();
        let mut strain = Strain::default();
        run(&mut strain, start, &[[100.0; 3]; 59]);
        let later = start + Duration::from_secs(4000);
        assert_eq!(strain.read([Some(100.0); 3], later), None);
        run(&mut strain, later, &[[100.0; 3]; 59]);
        let next = later + Duration::from_secs(59);
        assert_eq!(strain.read([None, Some(f32::NAN), None], next), None);
        assert_eq!(
            strain.read([Some(100.0); 3], next + Duration::from_secs(1)),
            None
        );
    }

    #[test]
    fn slow_readings_need_the_same_minute() {
        let start = Instant::now();
        let mut strain = Strain::default();
        let said: Vec<_> = (0..14)
            .map(|i| strain.read([None, Some(98.0), None], start + Duration::from_secs(5 * i)))
            .collect();
        assert_eq!(said.iter().position(Option::is_some), Some(12));
    }
}
