//! One word for the whole computer.
//!
//! Loads are averaged over the last samples and a word is left later than it is entered, so the
//! headline does not flicker while a program starts.
use super::TelemetrySnapshot;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum State {
    #[default]
    Unknown,
    Rest,
    Work,
    Load,
    Hot,
}

impl State {
    pub fn word(self) -> &'static str {
        match self {
            Self::Unknown => crate::lang::t("НЕТ ДАННЫХ"),
            Self::Rest => crate::lang::t("ПОКОЙ"),
            Self::Work => crate::lang::t("В ДЕЛЕ"),
            Self::Load => crate::lang::t("НАГРУЗКА"),
            Self::Hot => crate::lang::t("ПЕРЕГРЕВ"),
        }
    }
}

/// What the state is decided from. Loads are percent, temperatures degrees Celsius.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Readings {
    pub cpu: Option<f32>,
    pub gpu: Option<f32>,
    pub ram: Option<f32>,
    pub cpu_heat: Option<f32>,
    pub gpu_heat: Option<f32>,
}

impl Readings {
    pub fn of(snap: &TelemetrySnapshot) -> Self {
        let mean = |value: fn(&super::plot::HistorySample) -> Option<f32>| {
            let last: Vec<f32> = snap
                .history
                .samples()
                .iter()
                .rev()
                .take(5)
                .filter_map(value)
                .filter(|v| v.is_finite())
                .collect();
            (!last.is_empty()).then(|| last.iter().sum::<f32>() / last.len() as f32)
        };
        Self {
            cpu: mean(|s| s.cpu),
            gpu: mean(|s| s.gpu),
            ram: mean(|s| s.ram),
            cpu_heat: snap.cpu.temperature_celsius,
            gpu_heat: snap.gpu.temperature_celsius,
        }
    }

    fn busiest(&self) -> Option<(&'static str, f32)> {
        [
            (crate::lang::t("Процессор загружен"), self.cpu),
            (crate::lang::t("Видеокарта загружена"), self.gpu),
        ]
        .into_iter()
        .filter_map(|(name, v)| Some((name, v?)))
        .max_by(|a, b| a.1.total_cmp(&b.1))
    }
}

/// The next state and the reason for it.
pub fn judge(before: State, now: &Readings) -> (State, String) {
    let Some((name, load)) = now.busiest() else {
        return (
            State::Unknown,
            crate::lang::t("Датчики пока не ответили").into(),
        );
    };
    // The threshold drops by `slack` for a state that is already on screen.
    let holds = |state, value: Option<f32>, limit: f32, slack: f32| {
        value.is_some_and(|v| {
            v >= if before >= state {
                limit - slack
            } else {
                limit
            }
        })
    };
    let hot = |v, limit| holds(State::Hot, v, limit, 5.0);
    let ram = now.ram.unwrap_or(0.0);
    if hot(now.cpu_heat, 92.0) {
        let t = now.cpu_heat.unwrap_or_default();
        return (
            State::Hot,
            crate::tr!("Процессор нагрет до {} °C", format_args!("{t:.0}")),
        );
    }
    if hot(now.gpu_heat, 86.0) {
        let t = now.gpu_heat.unwrap_or_default();
        return (
            State::Hot,
            crate::tr!("Видеокарта нагрета до {} °C", format_args!("{t:.0}")),
        );
    }
    if holds(State::Load, now.ram, 92.0, 4.0) {
        return (
            State::Load,
            crate::tr!("Память почти заполнена: {}%", format_args!("{ram:.0}")),
        );
    }
    let state = if holds(State::Load, Some(load), 70.0, 12.0) {
        State::Load
    } else if holds(State::Work, Some(load), 25.0, 8.0) {
        State::Work
    } else {
        State::Rest
    };
    (
        state,
        crate::tr!("{} на {}%", name, format_args!("{load:.0}")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cpu(load: f32) -> Readings {
        Readings {
            cpu: Some(load),
            ..Default::default()
        }
    }

    #[test]
    fn words_follow_the_load_without_flicker() {
        let (rest, _) = judge(State::Unknown, &cpu(10.0));
        assert_eq!(rest, State::Rest);
        let (work, note) = judge(rest, &cpu(27.0));
        assert_eq!(
            (work, note.as_str()),
            (State::Work, "Процессор загружен на 27%")
        );
        assert_eq!(judge(work, &cpu(20.0)).0, State::Work, "держится у порога");
        assert_eq!(judge(work, &cpu(12.0)).0, State::Rest);
        let (load, _) = judge(work, &cpu(75.0));
        assert_eq!(judge(load, &cpu(61.0)).0, State::Load);
        assert_eq!(judge(work, &cpu(61.0)).0, State::Work);
    }

    #[test]
    fn heat_and_memory_come_first_and_silence_is_said() {
        let hot = Readings {
            gpu_heat: Some(88.0),
            ..cpu(5.0)
        };
        assert_eq!(judge(State::Rest, &hot).0, State::Hot);
        let full = Readings {
            ram: Some(95.0),
            ..cpu(5.0)
        };
        assert_eq!(judge(State::Rest, &full).0, State::Load);
        assert_eq!(judge(State::Load, &Readings::default()).0, State::Unknown);
    }
}
