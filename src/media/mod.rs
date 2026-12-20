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
