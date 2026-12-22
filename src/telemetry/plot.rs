//! Recent load history and its conversion to vector paths for the chart.

use std::collections::VecDeque;
use std::fmt::Write;

#[derive(Debug, Clone, Copy)]
pub struct HistorySample {
    pub cpu: Option<f32>,
    pub ram: Option<f32>,
    pub gpu: Option<f32>,
}

#[derive(Debug, Clone)]
pub struct HistoryRing {
    capacity: usize,
    samples: VecDeque<HistorySample>,
}

impl HistoryRing {
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.max(2);
        Self {
            capacity,
            samples: VecDeque::with_capacity(capacity),
        }
    }

    pub fn push(&mut self, sample: HistorySample) {
        if self.samples.len() >= self.capacity {
            self.samples.pop_front();
        }
        self.samples.push_back(sample);
    }

    pub fn samples(&self) -> &VecDeque<HistorySample> {
        &self.samples
    }

    /// SVG path of one series, newest sample at the right edge. Missing readings leave a gap.
    /// With `area` each run is closed down to the baseline.
    pub fn path(
        &self,
        value: fn(&HistorySample) -> Option<f32>,
        area: bool,
        width: f32,
        height: f32,
    ) -> String {
        let mut out = String::new();
        if width <= 0.0 || height <= 0.0 {
            return out;
        }
        let step = width / (self.capacity - 1) as f32;
        let first = self.capacity - self.samples.len();
        let mut last: Option<(f32, f32)> = None;
        let close = |out: &mut String, last: Option<(f32, f32)>| {
            if let (true, Some((x, _))) = (area, last) {
                let _ = write!(out, "L{x:.1} {height:.1} Z ");
            }
        };
        for (i, sample) in self.samples.iter().enumerate() {
            let Some(v) = value(sample).filter(|v| v.is_finite()) else {
                close(&mut out, last.take());
                continue;
            };
            let x = (first + i) as f32 * step;
            let y = height * (1.0 - v.clamp(0.0, 100.0) / 100.0);
            let _ = match last {
                Some(_) => write!(out, "L{x:.1} {y:.1} "),
                None if area => write!(out, "M{x:.1} {height:.1} L{x:.1} {y:.1} "),
                None => write!(out, "M{x:.1} {y:.1} "),
            };
            last = Some((x, y));
        }
        close(&mut out, last);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_keeps_gaps_and_right_edge() {
        let mut ring = HistoryRing::new(5);
        for cpu in [Some(0.0), None, Some(50.0), Some(100.0)] {
            ring.push(HistorySample {
                cpu,
                ram: None,
                gpu: None,
            });
        }
        let line = ring.path(|s| s.cpu, false, 40.0, 100.0);
        assert_eq!(line, "M10.0 100.0 M30.0 50.0 L40.0 0.0 ");
        let area = ring.path(|s| s.cpu, true, 40.0, 100.0);
        assert_eq!(area.matches('Z').count(), 2);
        assert!(ring.path(|s| s.ram, true, 40.0, 100.0).is_empty());
        assert!(ring.path(|s| s.cpu, false, 0.0, 100.0).is_empty());
    }

    #[test]
    fn ring_is_bounded() {
        let mut ring = HistoryRing::new(3);
        for i in 0..10 {
            ring.push(HistorySample {
                cpu: Some(i as f32),
                ram: None,
                gpu: None,
            });
        }
        assert_eq!(ring.samples().len(), 3);
        assert_eq!(ring.samples()[2].cpu, Some(9.0));
    }
}
