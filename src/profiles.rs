use crate::{
    actions::{Result, Runner},
    audio,
};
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
            crate::lang::t("Микрофон")
        } else {
            crate::lang::t("Громкость")
        },
        if mute {
            crate::lang::t(" (выкл.)")
        } else {
            ""
        }
    ))
}
pub async fn dispatch(r: &impl Runner, level: Option<u8>, unmute_mic: bool) -> Result<String> {
    let mut done = Vec::new();
    if let Some(n) = level {
        done.push(volume(r, false, &format!("{}%", n.min(100))).await?);
    }
    if unmute_mic {
        done.push(volume(r, true, "0").await?);
    }
    Ok(done.join(" · "))
}
pub async fn blur(r: &impl Runner, gaming: bool, saved: &mut Option<bool>) -> Result<String> {
    if !gaming && saved.is_none() {
        return Ok(String::new());
    }
    let data = r
        .run("hyprctl", &["-j", "getoption", "decoration:blur:enabled"])
        .await?;
    let value: serde_json::Value = serde_json::from_str(&data)
        .map_err(|_| crate::lang::t("Hyprland не сообщил состояние размытия"))?;
    // Reported as `bool` since the Lua configuration, as `int` before.
    let current = value["bool"]
        .as_bool()
        .or_else(|| value["int"].as_i64().map(|n| n != 0))
        .ok_or(crate::lang::t("Hyprland не сообщил состояние размытия"))?;
    let target = if gaming {
        false
    } else {
        saved.unwrap_or(current)
    };
    if current != target {
        crate::hypr::eval(
            r,
            &format!("hl.config({{ decoration = {{ blur = {{ enabled = {target} }} }} }})"),
        )
        .await?;
        if gaming {
            *saved = Some(current)
        }
    }
    if !gaming {
        *saved = None
    }
    Ok(if target {
        crate::lang::t("Размытие включено")
    } else {
        crate::lang::t("Размытие выключено")
    }
    .into())
}
#[tokio::test]
async fn night() {
    let r = crate::actions::tests::Mock(std::sync::Mutex::new(vec![
        ("wpctl set-volume @DEFAULT_AUDIO_SINK@ 12%", ""),
        ("wpctl get-volume @DEFAULT_AUDIO_SINK@", "Volume: 0.12"),
    ]));
    assert_eq!(
        dispatch(&r, Some(12), false).await.unwrap(),
        "Громкость 12%"
    );
    // A custom profile without a volume must not touch the system.
    assert_eq!(dispatch(&r, None, false).await.unwrap(), "");
}
#[tokio::test]
async fn restore_on_exit() {
    let r = crate::actions::tests::Mock(std::sync::Mutex::new(vec![
        (
            "hyprctl -j getoption decoration:blur:enabled",
            r#"{"option": "decoration:blur:enabled", "bool": true, "set": true }"#,
        ),
        (
            "hyprctl eval hl.config({ decoration = { blur = { enabled = false } } })",
            "ok",
        ),
        (
            "hyprctl -j getoption decoration:blur:enabled",
            r#"{"option": "decoration:blur:enabled", "bool": false, "set": true }"#,
        ),
        (
            "hyprctl eval hl.config({ decoration = { blur = { enabled = true } } })",
            "ok",
        ),
    ]));
    let mut saved = None;
    blur(&r, true, &mut saved).await.unwrap();
    assert_eq!(saved, Some(true));
    blur(&r, false, &mut saved).await.unwrap();
    assert_eq!(saved, None);
}
