use crate::actions::{Result, Runner};

#[derive(Debug, PartialEq)]
pub(crate) struct Track {
    pub player: String,
    pub name: String,
    pub status: String,
    pub title: String,
    pub artist: String,
}
const FORMAT: &str = "{{playerInstance}}\t{{playerName}}\t{{status}}\t{{title}}\t{{artist}}";
fn parse(raw: &str) -> Option<Track> {
    raw.lines()
        .filter_map(|line| {
            let mut fields = line.splitn(5, '\t');
            let track = Track {
                player: fields.next()?.into(),
                name: fields.next()?.into(),
                status: fields.next()?.into(),
                title: fields.next()?.into(),
                artist: fields.next()?.into(),
            };
            (!track.player.is_empty()
                && matches!(track.status.as_str(), "Playing" | "Paused" | "Stopped"))
            .then_some(track)
        })
        .min_by_key(|t| match t.status.as_str() {
            "Playing" => 0,
            "Paused" => 1,
            _ => 2,
        })
}
pub(crate) async fn read(r: &impl Runner) -> Result<Option<Track>> {
    match r
        .run(
            "playerctl",
            &["--all-players", "metadata", "--format", FORMAT],
        )
        .await
    {
        Ok(s) => Ok(parse(&s)),
        Err(e) if e.contains("No players found") => Ok(None),
        Err(e) => Err(e),
    }
}
pub(crate) async fn control(r: &impl Runner, player: &str, id: i32) -> Result<()> {
    let verb = match id {
        0 => "previous",
        1 => "play-pause",
        2 => "next",
        _ => return Err(crate::lang::t("Нет такой команды").into()),
    };
    if player.is_empty() {
        return Err(crate::lang::t("Нет плеера").into());
    }
    r.run("playerctl", &["--player", player, verb])
        .await
        .map(drop)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn playing_first() {
        let t = parse("vlc\tvlc\tPaused\tOne\tArtist\nfirefox.instance3\tfirefox\tPlaying\tДва\t")
            .unwrap();
        assert_eq!(t.player, "firefox.instance3");
        assert_eq!(t.title, "Два");
        assert_eq!(t.artist, "");
        assert!(parse("").is_none());
    }

    #[tokio::test]
    async fn controls_target_selected_instance() {
        let r = crate::actions::tests::Mock(std::sync::Mutex::new(vec![
            ("playerctl --player firefox.instance3 previous", ""),
            ("playerctl --player firefox.instance3 play-pause", ""),
            ("playerctl --player firefox.instance3 next", ""),
        ]));
        assert!(control(&r, "", 1).await.is_err());
        for id in 0..3 {
            control(&r, "firefox.instance3", id).await.unwrap();
        }
        assert!(r.0.lock().unwrap().is_empty());
    }
}

pub(crate) struct ProgressInfo {
    pub fraction: f32,
    pub speed: Option<String>,
    pub eta: Option<String>,
}

pub(crate) fn progress_info(line: &str) -> Option<ProgressInfo> {
    let rest = line.strip_prefix("P:")?;
    let mut parts = rest.split('|');
    let pct_str = parts.next()?.trim().strip_suffix('%')?;
    let n = pct_str.parse::<f32>().ok()?;
    if !n.is_finite() {
        return None;
    }
    let clean = |s: Option<&str>| {
        s.map(str::trim)
            .filter(|v| {
                !v.is_empty()
                    && !v.eq_ignore_ascii_case("na")
                    && !v.eq_ignore_ascii_case("n/a")
                    && !v.eq_ignore_ascii_case("unknown")
            })
            .map(ToString::to_string)
    };
    Some(ProgressInfo {
        fraction: (n / 100.).clamp(0., 0.99),
        speed: clean(parts.next()),
        eta: clean(parts.next()),
    })
}

#[cfg(test)]
pub(crate) fn percent(line: &str) -> Option<f32> {
    progress_info(line).map(|p| p.fraction)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeMetadata {
    pub title: String,
    pub meta: String,
}

pub(crate) fn validate_web_url(url: &str) -> Result<()> {
    let u = reqwest::Url::parse(url).map_err(|_| crate::lang::t("Проверьте ссылку"))?;
    if !matches!(u.scheme(), "https" | "http")
        || u.host().is_none()
        || !u.username().is_empty()
        || u.password().is_some()
    {
        return Err(crate::lang::t("Нужна веб-ссылка (http/https)").into());
    }
    Ok(())
}

pub async fn probe_url(url: &str) -> Result<ProbeMetadata> {
    let trimmed = url.trim();
    validate_web_url(trimmed)?;
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(25),
        tokio::process::Command::new("yt-dlp")
            .args([
                "--ignore-config",
                "--no-playlist",
                "--no-download",
                "--dump-single-json",
                "--",
                trimmed,
            ])
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| crate::lang::t("Сайт не ответил за 25 секунд"))?
    .map_err(|_| crate::lang::t("Установите yt-dlp для проверки и загрузки видео"))?;

    if !out.status.success() {
        let detail = String::from_utf8_lossy(&out.stderr);
        return Err(format!("yt-dlp: {}", crate::converter::reason(&detail)));
    }
    let v: serde_json::Value = serde_json::from_slice(&out.stdout)
        .map_err(|_| crate::lang::t("Некорректный ответ yt-dlp"))?;
    let title = v["title"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(crate::lang::t("Без названия"))
        .to_string();
    let mut parts = Vec::new();
    if let Some(h) = v["height"].as_u64() {
        parts.push(format!("{h}p"));
    }
    if let Some(dur) = v["duration_string"].as_str().filter(|s| !s.is_empty()) {
        parts.push(dur.to_string());
    }
    if let Some(ext) = v["ext"].as_str().filter(|s| !s.is_empty()) {
        parts.push(ext.to_uppercase());
    }
    if let Some(ch) = v["uploader"].as_str().filter(|s| !s.is_empty()) {
        parts.push(ch.to_string());
    }
    let meta = if parts.is_empty() {
        crate::lang::t("Источник подтверждён").to_string()
    } else {
        parts.join(" · ")
    };
    Ok(ProbeMetadata { title, meta })
}

pub(crate) fn download_args(url: &str, f: usize, q: usize, dir: &str) -> Result<Vec<String>> {
    validate_web_url(url)?;
    let mut a = vec![
        "--ignore-config",
        "--no-playlist",
        "--no-overwrites",
        "--newline",
        "--progress",
        "--progress-template",
        "download:P:%(progress._percent_str)s|%(progress._speed_str)s|%(progress._eta_str)s",
        "--print",
        "after_move:FILE:%(filepath)s",
        "-P",
        dir,
        "-o",
        // The quality is part of the name: otherwise yt-dlp returns the earlier file.
        match (f, q) {
            (0, _) => "%(title).120B [%(id)s]%(height& {}p|)s.%(ext)s",
            (1, 4) => "%(title).120B [%(id)s] 320k.%(ext)s",
            _ => "%(title).120B [%(id)s].%(ext)s",
        },
    ];
    let height = ["", "[height<=1080]", "[height<=720]", "[height<=480]"][q.min(3)];
    let spec = format!("bv*{height}+ba/b{height}");
    match f {
        0 if q < 4 => a.extend(["-f", &spec, "--recode-video", "mp4"]),
        1 => a.extend([
            "-x",
            "--audio-format",
            "mp3",
            "--audio-quality",
            if q == 4 { "320K" } else { "0" },
        ]),
        2 | 3 => a.extend([
            "--skip-download",
            "--write-thumbnail",
            "--convert-thumbnails",
            if f == 2 { "jpg" } else { "png" },
            "--print",
            "after_video:FILE:%(thumbnails.-1.filepath)s",
        ]),
        _ => return Err(crate::lang::t("Для 320k выберите MP3").into()),
    }
    a.extend(["--", url]);
    Ok(a.into_iter().map(String::from).collect())
}
#[test]
fn downloader() {
    let a = download_args("https://example.invalid", 0, 2, "/tmp").unwrap();
    assert!(a.iter().any(|v| v.contains("height<=720")));
    assert_eq!(percent("P: 47%"), Some(0.47));
    let info = progress_info("P: 62.5%|12.4MiB/s|00:14").unwrap();
    assert!((info.fraction - 0.625).abs() < 0.001);
    assert_eq!(info.speed.as_deref(), Some("12.4MiB/s"));
    assert_eq!(info.eta.as_deref(), Some("00:14"));
    let na = progress_info("P: 10%|N/A|Unknown").unwrap();
    assert_eq!(na.speed, None);
    assert_eq!(na.eta, None);
    assert!(download_args("file:///tmp/a", 0, 0, "/tmp").is_err());
}
