use crate::actions::{Result, Runner};

pub(crate) fn target(input: bool) -> &'static str {
    if input {
        "@DEFAULT_AUDIO_SOURCE@"
    } else {
        "@DEFAULT_AUDIO_SINK@"
    }
}
pub(crate) fn volume(raw: &str) -> Result<(i32, bool)> {
    let v = raw
        .strip_prefix("Volume:")
        .and_then(|s| s.split_whitespace().next())
        .and_then(|s| s.parse::<f32>().ok())
        .filter(|v| v.is_finite() && *v >= 0.)
        .ok_or(crate::lang::t("Не удалось прочитать громкость"))?;
    Ok(((100. * v).round() as i32, raw.contains("[MUTED]")))
}
#[derive(Default, Debug)]
pub(crate) struct Channel {
    pub devices: Vec<(u32, String)>,
    pub selected: Option<usize>,
    pub level: Option<(i32, bool)>,
}
fn devices(raw: &str) -> [Channel; 2] {
    let mut channels = [Channel::default(), Channel::default()];
    let mut audio = false;
    let mut section = None;
    for line in raw.lines() {
        let text = line.trim_start_matches(|c: char| c.is_whitespace() || "│├└─".contains(c));
        match text {
            "Audio" => {
                audio = true;
                section = None;
                continue;
            }
            "Video" | "Settings" => break,
            "Sinks:" if audio => {
                section = Some(0usize);
                continue;
            }
            "Sources:" if audio => {
                section = Some(1usize);
                continue;
            }
            s if s.ends_with(':') => {
                section = None;
                continue;
            }
            _ => {}
        }
        let Some(i) = section else { continue };
        let Some((id, name)) = text.trim_start_matches('*').trim().split_once('.') else {
            continue;
        };
        let Ok(id) = id.trim().parse::<u32>() else {
            continue;
        };
        let name = name.split(" [vol:").next().unwrap_or_default().trim();
        if name.is_empty() {
            continue;
        }
        let group = &mut channels[i];
        if text.starts_with('*') {
            group.selected = Some(group.devices.len())
        }
        group.devices.push((id, name.to_string()));
    }
    channels
}
pub(crate) async fn read(r: &impl Runner) -> Result<[Channel; 2]> {
    let mut channels = devices(&r.run("wpctl", &["status"]).await?);
    for (i, c) in channels.iter_mut().enumerate() {
        if let Ok(raw) = r.run("wpctl", &["get-volume", target(i == 1)]).await {
            c.level = volume(&raw).ok();
        }
    }
    Ok(channels)
}
pub(crate) enum Change {
    Volume(i32),
    Mute,
    Default(u32, String),
}
pub(crate) async fn change(r: &impl Runner, input: bool, action: Change) -> Result<()> {
    let target = target(input);
    match action {
        Change::Volume(v) => {
            r.run(
                "wpctl",
                &["set-volume", target, &format!("{}%", v.clamp(0, 100))],
            )
            .await?
        }
        Change::Mute => r.run("wpctl", &["set-mute", target, "toggle"]).await?,
        Change::Default(id, name) => {
            let current = devices(&r.run("wpctl", &["status"]).await?);
            if !current[usize::from(input)].devices.contains(&(id, name)) {
                return Err(crate::lang::t("Список устройств изменился").into());
            }
            r.run("wpctl", &["set-default", &id.to_string()]).await?
        }
    };
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_volume() {
        assert_eq!(volume("Volume: 0.645 [MUTED]").unwrap(), (65, true));
        assert_eq!(volume("Volume: 1.20").unwrap(), (120, false));
        assert!(volume("Volume: NaN").is_err());
    }
    #[test]
    fn audio_sections_only() {
        let [sink, mic] = devices(
            "Audio\n ├─ Sinks:\n │    10. USB\n │ *  42. Speakers [vol: 0.82]\n ├─ Sources:\n │ * 73. Mic. USB [vol: 1.00 MUTED]\n └─ Streams:\n  88. player\nVideo\n ├─ Sources:\n  95. Camera",
        );
        assert_eq!(sink.selected, Some(1));
        assert_eq!(sink.devices[1], (42, "Speakers".into()));
        assert_eq!(mic.devices, [(73, "Mic. USB".into())]);
    }
    #[tokio::test]
    async fn reject_reused_id() {
        let r = crate::actions::tests::Mock(std::sync::Mutex::new(vec![(
            "wpctl status",
            "Audio\nSinks:\n* 42. Different",
        )]));
        assert!(
            change(&r, false, Change::Default(42, "USB".into()))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn isolated_read_and_control() {
        let status = "Audio\nSinks:\n* 44. USB\nSources:\n  72. Mic";
        let r = crate::actions::tests::Mock(std::sync::Mutex::new(vec![
            ("wpctl status", status),
            ("wpctl get-volume @DEFAULT_AUDIO_SINK@", "Volume: 0.64"),
            ("wpctl get-volume @DEFAULT_AUDIO_SOURCE@", "missing"),
            ("wpctl set-volume @DEFAULT_AUDIO_SINK@ 100%", ""),
            ("wpctl set-mute @DEFAULT_AUDIO_SOURCE@ toggle", ""),
            ("wpctl status", status),
            ("wpctl set-default 72", ""),
        ]));
        let [out, mic] = read(&r).await.unwrap();
        assert_eq!(out.level, Some((64, false)));
        assert!(mic.level.is_none());
        change(&r, false, Change::Volume(101)).await.unwrap();
        change(&r, true, Change::Mute).await.unwrap();
        change(&r, true, Change::Default(72, "Mic".into()))
            .await
            .unwrap();
        assert!(r.0.lock().unwrap().is_empty());
    }
}

/// One sound a program is playing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Sound {
    pub id: i32,
    pub program: String,
    /// What it is, as the program says; empty when that adds nothing.
    pub title: String,
    pub volume: i32,
    pub muted: bool,
}

pub(crate) fn streams(raw: &str) -> Result<Vec<Sound>> {
    let rows: Vec<serde_json::Value> =
        serde_json::from_str(raw).map_err(|_| crate::lang::t("Ошибка данных pactl"))?;
    Ok(rows
        .iter()
        .filter_map(|v| {
            let props = &v["properties"];
            let title = props["media.name"].as_str().unwrap_or_default().trim();
            let name = props["application.name"]
                .as_str()
                .filter(|name| !name.trim().is_empty())
                .or((!title.is_empty()).then_some(title))
                .unwrap_or(crate::lang::t("Аудиопоток"));
            let level = v["volume"]
                .as_object()?
                .values()
                .filter_map(|c| {
                    c["value_percent"]
                        .as_str()?
                        .trim_end_matches('%')
                        .parse::<i32>()
                        .ok()
                })
                .max()?;
            Some(Sound {
                id: i32::try_from(v["index"].as_i64()?).ok()?,
                program: name.into(),
                title: if title == name { "" } else { title }.into(),
                volume: level,
                muted: v["mute"].as_bool()?,
            })
        })
        .collect())
}
pub(crate) async fn list(r: &impl Runner) -> Result<Vec<Sound>> {
    streams(
        &r.run("pactl", &["-f", "json", "list", "sink-inputs"])
            .await?,
    )
}
/// Changes one sound of a program, or with a negative `id` all of them. A negative volume turns
/// the sound off, or on again when nothing of it is heard.
pub(crate) async fn mix(r: &impl Runner, id: i32, name: &str, v: i32) -> Result<()> {
    let mut all = list(r).await?;
    all.retain(|s| s.program == name && (id < 0 || s.id == id));
    if all.is_empty() {
        return Err(crate::lang::t("Поток завершён").into());
    }
    let (cmd, value) = if v < 0 {
        let silent = all.iter().all(|s| s.muted);
        ("set-sink-input-mute", if silent { "0" } else { "1" }.into())
    } else {
        ("set-sink-input-volume", format!("{}%", v.min(100)))
    };
    // A sound may end at any moment; the others are changed all the same.
    let (mut done, mut failure) = (false, None);
    for sound in all {
        match r.run("pactl", &[cmd, &sound.id.to_string(), &value]).await {
            Ok(_) => done = true,
            Err(e) => failure = Some(e),
        }
    }
    match failure {
        Some(e) if !done => Err(e),
        _ => Ok(()),
    }
}
/// Computes real stereo RMS levels (normalized 0.0..=1.0 across -60..0 dBFS) and formatted dBFS labels
/// from interleaved 16-bit signed little-endian stereo PCM bytes. Returns (0.0, 0.0) on silence.
pub(crate) fn compute_stereo_levels(pcm_s16le: &[u8]) -> (f32, f32, String, String) {
    let frames = pcm_s16le.len() / 4;
    if frames == 0 {
        return (0.0, 0.0, "−∞".into(), "−∞".into());
    }
    let mut sum_l = 0.0f64;
    let mut sum_r = 0.0f64;
    for chunk in pcm_s16le.as_chunks::<4>().0 {
        let l = i16::from_le_bytes([chunk[0], chunk[1]]) as f64 / 32768.0;
        let r = i16::from_le_bytes([chunk[2], chunk[3]]) as f64 / 32768.0;
        sum_l += l * l;
        sum_r += r * r;
    }
    let rms_l = (sum_l / frames as f64).sqrt();
    let rms_r = (sum_r / frames as f64).sqrt();

    let to_meter = |rms: f64| -> (f32, String) {
        if rms <= 1e-3 {
            // Below -60 dBFS -> genuine silence resting at 0
            (0.0, "−∞".into())
        } else {
            let db = (20.0 * rms.log10()).clamp(-60.0, 0.0);
            let norm = ((db + 60.0) / 60.0).clamp(0.0, 1.0) as f32;
            (norm, format!("{db:.0}"))
        }
    };

    let (nl, dl) = to_meter(rms_l);
    let (nr, dr) = to_meter(rms_r);
    (nl, nr, dl, dr)
}

/// Captures live stereo PCM audio levels from PipeWire/PulseAudio (`parec`) while active.
/// Automatically terminates the child process when `stop` signals or when dropped.
pub(crate) async fn stream_levels(
    mic: bool,
    mut on_level: impl FnMut(f32, f32, String, String, bool),
    mut stop: tokio::sync::watch::Receiver<bool>,
) {
    use std::process::Stdio;
    use tokio::io::AsyncReadExt;
    use tokio::process::Command;

    let device = if mic {
        "@DEFAULT_SOURCE@"
    } else {
        "@DEFAULT_MONITOR@"
    };
    let mut child = match Command::new("parec")
        .args([
            "--raw",
            "--format=s16le",
            "--channels=2",
            "--rate=16000",
            "--latency-msec=40",
            "-d",
            device,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
    {
        Ok(c) => c,
        Err(_) => {
            on_level(0.0, 0.0, "−∞".into(), "−∞".into(), false);
            return;
        }
    };

    let Some(mut stdout) = child.stdout.take() else {
        on_level(0.0, 0.0, "−∞".into(), "−∞".into(), false);
        return;
    };

    // 40 ms @ 16000 Hz stereo s16le = 2560 bytes
    let mut buf = [0u8; 2560];
    on_level(0.0, 0.0, "−∞".into(), "−∞".into(), true);

    loop {
        if *stop.borrow() {
            break;
        }
        tokio::select! {
            _ = stop.changed() => {
                if *stop.borrow() { break; }
            }
            res = tokio::time::timeout(std::time::Duration::from_millis(250), stdout.read_exact(&mut buf)) => {
                match res {
                    Ok(Ok(_)) => {
                        let (l, r, dl, dr) = compute_stereo_levels(&buf);
                        on_level(l, r, dl, dr, true);
                    }
                    Ok(Err(_)) => break,
                    Err(_) => {
                        // Stream idle / paused -> honest resting zero
                        on_level(0.0, 0.0, "−∞".into(), "−∞".into(), true);
                    }
                }
            }
        }
    }

    let _ = child.kill().await;
    on_level(0.0, 0.0, "−∞".into(), "−∞".into(), false);
}

#[test]
fn stereo_rms_levels_silence_and_signal() {
    let silence = vec![0u8; 2560];
    let (l, r, dl, dr) = compute_stereo_levels(&silence);
    assert_eq!(l, 0.0);
    assert_eq!(r, 0.0);
    assert_eq!(dl, "−∞");
    assert_eq!(dr, "−∞");

    // Left = full scale (+32767 -> ~0 dBFS -> ~1.0), Right = ~10% amplitude (~-20 dBFS -> ~0.67)
    let mut pcm = Vec::with_capacity(2560);
    for _ in 0..640 {
        pcm.extend_from_slice(&32767i16.to_le_bytes());
        pcm.extend_from_slice(&3276i16.to_le_bytes());
    }
    let (l, r, _, _) = compute_stereo_levels(&pcm);
    assert!(l > 0.98, "expected full scale left, got {l}");
    assert!(r > 0.60 && r < 0.72, "expected ~-20dB right, got {r}");
}

#[tokio::test]
async fn mock_mixer() {
    let raw = r#"[{"index":45,"properties":{"application.name":"VLC","media.name":"Фильм"},"volume":{"mono":{"value_percent":"52%"}},"mute":false},
        {"index":46,"properties":{"application.name":"VLC","media.name":"VLC"},"volume":{"mono":{"value_percent":"30%"}},"mute":true}]"#;
    let sounds = streams(raw).unwrap();
    assert_eq!(
        sounds[0],
        Sound {
            id: 45,
            program: "VLC".into(),
            title: "Фильм".into(),
            volume: 52,
            muted: false
        }
    );
    assert_eq!(sounds[1].title, "");
    let r = crate::actions::tests::Mock(std::sync::Mutex::new(vec![
        ("pactl -f json list sink-inputs", raw),
        ("pactl set-sink-input-mute 45 1", ""),
        ("pactl -f json list sink-inputs", raw),
        ("pactl set-sink-input-volume 45 70%", ""),
        ("pactl set-sink-input-volume 46 70%", ""),
    ]));
    mix(&r, 45, "VLC", -1).await.unwrap();
    mix(&r, -1, "VLC", 70).await.unwrap();
    assert!(r.0.lock().unwrap().is_empty());
}
