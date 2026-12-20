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
        _ => return Err("Нет такой команды".into()),
    };
    if player.is_empty() {
        return Err("Нет плеера".into());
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

pub(crate) fn percent(line: &str) -> Option<f32> {
    let n = line
        .strip_prefix("P:")?
        .trim()
        .strip_suffix('%')?
        .parse::<f32>()
        .ok()?;
    n.is_finite().then_some((n / 100.).clamp(0., 0.99))
}
pub(crate) fn download_args(url: &str, f: usize, q: usize, dir: &str) -> Result<Vec<String>> {
    let u = reqwest::Url::parse(url).map_err(|_| "Проверьте ссылку")?;
    if !matches!(u.scheme(), "https" | "http")
        || u.host().is_none()
        || !u.username().is_empty()
        || u.password().is_some()
    {
        return Err("Нужна веб-ссылка".into());
    }
    let mut a = vec![
        "--ignore-config",
        "--no-playlist",
        "--no-overwrites",
        "--newline",
        "--progress",
        "--progress-template",
        "download:P:%(progress._percent_str)s",
        "--print",
        "after_move:FILE:%(filepath)s",
        "-P",
        dir,
        "-o",
        "%(title).120B [%(id)s].%(ext)s",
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
        _ => return Err("Для 320k выберите MP3".into()),
    }
    a.extend(["--", url]);
    Ok(a.into_iter().map(String::from).collect())
}
#[test]
fn downloader() {
    let a = download_args("https://example.invalid", 0, 2, "/tmp").unwrap();
    assert!(a.iter().any(|v| v.contains("height<=720")));
    assert_eq!(percent("P: 47%"), Some(0.47));
    assert!(download_args("file:///tmp/a", 0, 0, "/tmp").is_err());
}
