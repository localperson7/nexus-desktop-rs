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
        .ok_or("Не удалось прочитать громкость")?;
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
                return Err("Список устройств изменился".into());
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

pub(crate) fn streams(raw: &str) -> Result<Vec<(i32, String, i32, bool)>> {
    let rows: Vec<serde_json::Value> =
        serde_json::from_str(raw).map_err(|_| "Ошибка данных pactl")?;
    Ok(rows
        .iter()
        .filter_map(|v| {
            let props = &v["properties"];
            let name = props["application.name"]
                .as_str()
                .or_else(|| props["media.name"].as_str())
                .unwrap_or("Аудиопоток");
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
            Some((
                i32::try_from(v["index"].as_i64()?).ok()?,
                name.into(),
                level,
                v["mute"].as_bool()?,
            ))
        })
        .collect())
}
pub(crate) async fn list(r: &impl Runner) -> Result<Vec<(i32, String, i32, bool)>> {
    streams(
        &r.run("pactl", &["-f", "json", "list", "sink-inputs"])
            .await?,
    )
}
pub(crate) async fn mix(r: &impl Runner, id: i32, name: &str, v: i32) -> Result<()> {
    if !list(r).await?.iter().any(|s| s.0 == id && s.1 == name) {
        return Err("Поток завершён".into());
    }
    let (cmd, value) = if v < 0 {
        ("set-sink-input-mute", "toggle".into())
    } else {
        ("set-sink-input-volume", format!("{}%", v.min(100)))
    };
    r.run("pactl", &[cmd, &id.to_string(), &value])
        .await
        .map(drop)
}
pub(crate) async fn preset(r: &impl Runner, id: i32) -> Result<()> {
    let vol = *[55, 45, 35, 12]
        .get(id as usize)
        .ok_or("Недоступный режим")?;
    change(r, false, Change::Volume(vol)).await
}
#[tokio::test]
async fn mock_mixer() {
    let raw = r#"[{"index":45,"properties":{"application.name":"VLC"},"volume":{"mono":{"value_percent":"52%"}},"mute":false}]"#;
    assert_eq!(streams(raw).unwrap(), [(45, "VLC".into(), 52, false)]);
    let r = crate::actions::tests::Mock(std::sync::Mutex::new(vec![
        ("pactl -f json list sink-inputs", raw),
        ("pactl set-sink-input-mute 45 toggle", ""),
        ("wpctl set-volume @DEFAULT_AUDIO_SINK@ 12%", ""),
    ]));
    mix(&r, 45, "VLC", -1).await.unwrap();
    preset(&r, 3).await.unwrap();
}
