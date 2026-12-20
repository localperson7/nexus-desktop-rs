use crate::{
    actions::{Result, Runner},
    audio,
};
pub fn level(profile: &str) -> Option<i32> {
    match profile {
        "Игровой" => Some(55),
        "Рабочий" | "Фокус / Код" => Some(40),
        "Ночной" => Some(12),
        "Стрим / Медиа" => Some(45),
        _ => None,
    }
}
async fn volume(r: &impl Runner, mic: bool, value: &str) -> Result<String> {
    let target = audio::target(mic);
    r.run(
        "wpctl",
        &[if mic { "set-mute" } else { "set-volume" }, target, value],
    )
    .await?;
    let (n, mute) = audio::volume(&r.run("wpctl", &["get-volume", target]).await?)?;
    Ok(format!(
        "{} {n}%{}",
        if mic {
            "Микрофон"
        } else {
            "Выход"
        },
        if mute { " (выкл.)" } else { "" }
    ))
}
pub async fn dispatch(r: &impl Runner, name: &str, mic: bool) -> String {
    let Some(n) = level(name) else {
        return "Пользовательский · без системных действий".into();
    };
    let mut info = volume(r, false, &format!("{n}%"))
        .await
        .unwrap_or_else(|e| e);
    if name == "Стрим / Медиа" {
        info.push_str(" · ");
        info += &if mic {
            volume(r, true, "0").await.unwrap_or_else(|e| e)
        } else {
            "Микрофон без изменений".into()
        };
    }
    info
}
pub async fn blur(r: &impl Runner, gaming: bool, saved: &mut Option<bool>) -> Result<String> {
    if !gaming && saved.is_none() {
        return Ok(String::new());
    }
    let key = "decoration:blur:enabled";
    let data = r.run("hyprctl", &["-j", "getoption", key]).await?;
    let current = serde_json::from_str::<serde_json::Value>(&data)
        .ok()
        .and_then(|v| v["int"].as_i64())
        .ok_or("Нет значения blur")?
        != 0;
    let target = if gaming {
        false
    } else {
        saved.unwrap_or(current)
    };
    if current != target {
        let response = r
            .run("hyprctl", &["keyword", key, if target { "1" } else { "0" }])
            .await?;
        if response.trim() != "ok" {
            return Err("Hyprland отклонил изменение".into());
        }
        if gaming {
            *saved = Some(current)
        }
    }
    if !gaming {
        *saved = None
    }
    Ok(if target {
        "Blur включён"
    } else {
        "Blur выключен"
    }
    .into())
}
#[tokio::test]
async fn night() {
    let r = crate::actions::tests::Mock(std::sync::Mutex::new(vec![
        ("wpctl set-volume @DEFAULT_AUDIO_SINK@ 12%", ""),
        ("wpctl get-volume @DEFAULT_AUDIO_SINK@", "Volume: 0.12"),
    ]));
    assert_eq!(dispatch(&r, "Ночной", false).await, "Выход 12%");
}
#[tokio::test]
async fn restore_on_exit() {
    let r = crate::actions::tests::Mock(std::sync::Mutex::new(vec![
        (
            "hyprctl -j getoption decoration:blur:enabled",
            r#"{"int":1}"#,
        ),
        ("hyprctl keyword decoration:blur:enabled 0", "ok"),
        (
            "hyprctl -j getoption decoration:blur:enabled",
            r#"{"int":0}"#,
        ),
        ("hyprctl keyword decoration:blur:enabled 1", "ok"),
    ]));
    let mut saved = None;
    blur(&r, true, &mut saved).await.unwrap();
    assert_eq!(saved, Some(true));
    blur(&r, false, &mut saved).await.unwrap();
    assert_eq!(saved, None);
}
