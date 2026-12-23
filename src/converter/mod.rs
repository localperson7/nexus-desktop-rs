use crate::actions::{Linux, Result, Runner};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    process::Command,
};

/// The answer of a job that the user stopped.
pub const STOPPED: &str = "Остановлено";

pub fn output(path: &Path, format: usize) -> Result<PathBuf> {
    let ext = [
        "mp4", "webm", "gif", "mp3", "wav", "flac", "png", "jpg", "webp",
    ]
    .get(format)
    .ok_or(crate::lang::t("Формат"))?;
    let stem = path.file_stem().ok_or(crate::lang::t("Имя файла"))?;
    let named = |suffix: String| {
        let mut name = stem.to_owned();
        name.push(format!("-nexus{suffix}.{ext}"));
        path.with_file_name(name)
    };
    // First free name: converting again must not touch the earlier result.
    Ok(std::iter::once(named(String::new()))
        .chain((2..1000).map(|n| named(format!("-{n}"))))
        .find(|p| !p.exists())
        .ok_or(crate::lang::t("Слишком много копий рядом с файлом"))?)
}
fn args(src: &str, dst: &str, f: usize, q: usize) -> Vec<String> {
    let mut v = vec![
        "-nostdin",
        "-n",
        "-v",
        "error",
        "-progress",
        "pipe:1",
        "-protocol_whitelist",
        "file",
        "-i",
        src,
    ];
    match f {
        0 | 1 => v.extend([
            "-c:v",
            if f == 0 { "libx264" } else { "libvpx-vp9" },
            "-crf",
            ["18", "24", "32"][q],
            "-pix_fmt",
            "yuv420p",
            // 4:2:0 needs even dimensions; screen recordings and GIFs often have odd ones.
            "-vf",
            "scale=trunc(iw/2)*2:trunc(ih/2)*2",
        ]),
        2 => v.extend(["-vf", ["fps=25", "fps=15", "fps=10"][q]]),
        3 => v.extend(["-vn", "-b:a", ["320k", "192k", "128k"][q]]),
        4 | 5 => v.push("-vn"),
        _ => {
            v.extend(["-frames:v", "1", "-update", "1"]);
            match f {
                7 => v.extend(["-q:v", ["2", "5", "9"][q]]),
                8 => v.extend(["-quality", ["95", "80", "60"][q]]),
                _ => {}
            }
        }
    }
    v.push(dst);
    v.into_iter().map(String::from).collect()
}
async fn dialog(zenity: &[&str], kdialog: &[&str]) -> Result<Option<String>> {
    // A second click must not open a second dialog.
    static OPEN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let Ok(_open) = OPEN.try_lock() else {
        return Ok(None);
    };
    for (bin, args) in [("zenity", zenity), ("kdialog", kdialog)] {
        if let Ok(out) = Command::new(bin)
            .args(args)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output()
            .await
        {
            let path = String::from_utf8_lossy(&out.stdout).trim_end().to_string();
            match out.status.code() {
                Some(0) => return Ok((!path.is_empty()).then_some(path)),
                Some(1) => return Ok(None),
                // It did not even open: try the next one.
                _ => {}
            }
        }
    }
    Err(crate::lang::t("Не удалось открыть выбор файла: проверьте zenity или kdialog").into())
}

/// `Ok(None)` means the user closed the dialog.
pub async fn picker() -> Result<Option<String>> {
    dialog(&["--file-selection"], &["--getopenfilename"]).await
}
pub async fn dir_picker() -> Result<Option<String>> {
    dialog(
        &["--file-selection", "--directory"],
        &["--getexistingdirectory"],
    )
    .await
}

pub async fn default_media_dir() -> String {
    Linux
        .run("xdg-user-dir", &["DOWNLOAD"])
        .await
        .ok()
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Downloads")))
        .map(|p| p.join("NEXUS Media").display().to_string())
        .unwrap_or_else(|| "~/Downloads/NEXUS Media".to_string())
}

/// A small picture of a file, ready to be shown.
pub struct Thumbnail {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// The picture itself or the first frame of a video; `None` for sound and unreadable files.
pub async fn thumbnail(path: &Path) -> Option<Thumbnail> {
    let filter = "scale=960:960:force_original_aspect_ratio=decrease";
    let work = Command::new("ffmpeg")
        .args(["-v", "error", "-protocol_whitelist", "file,pipe", "-i"])
        // `file:` keeps a name like `concat:…` from being read as a protocol.
        .arg(format!("file:{}", path.to_str()?))
        .args(["-map", "0:v:0", "-frames:v", "1", "-vf", filter])
        .args(["-pix_fmt", "rgba", "-c:v", "pam", "-f", "image2pipe", "-"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    let out = tokio::time::timeout(Duration::from_secs(15), work)
        .await
        .ok()?
        .ok()?;
    parse_pam(&out.stdout)
}

fn parse_pam(data: &[u8]) -> Option<Thumbnail> {
    const END: &[u8] = b"ENDHDR\n";
    let head = data.windows(END.len()).take(256).position(|w| w == END)?;
    let text = std::str::from_utf8(&data[..head]).ok()?;
    let field = |name: &str| -> Option<u32> {
        text.lines()
            .find_map(|l| l.strip_prefix(name)?.trim().parse().ok())
    };
    let (width, height) = (field("WIDTH")?, field("HEIGHT")?);
    let size = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    let rgba = data.get(head + END.len()..)?.get(..size)?.to_vec();
    (field("DEPTH")? == 4 && size > 0).then_some(Thumbnail {
        width,
        height,
        rgba,
    })
}

pub struct Job {
    pub input: String,
    pub format: usize,
    pub quality: usize,
    /// Target folder for downloads; `None` converts a local file next to the original.
    pub folder: Option<String>,
}

fn target_folder(raw: &str) -> Result<PathBuf> {
    let raw = raw.trim();
    let path = match raw.strip_prefix("~/") {
        Some(rest) => {
            PathBuf::from(std::env::var_os("HOME").ok_or(crate::lang::t("Не задан HOME"))?)
                .join(rest)
        }
        None => PathBuf::from(raw),
    };
    if !path.is_absolute() {
        return Err(crate::lang::t("Укажите полный путь к папке").into());
    }
    Ok(path)
}

/// Last meaningful line of a tool's error output, without its log prefix.
pub(crate) fn reason(stderr: &str) -> String {
    stderr
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("Conversion failed"))
        .map(|l| l.trim_start_matches("ERROR: ").chars().take(160).collect())
        .unwrap_or_else(|| crate::lang::t("неизвестная ошибка").into())
}

pub async fn run(
    job: Job,
    cancelled: impl Future<Output = ()>,
    progress: impl Fn(f32, Option<String>, Option<String>),
) -> Result<String> {
    let download = job.folder.is_some();
    let mut duration = 0.;
    let mut path = String::new();
    let mut partial = None::<PathBuf>;
    let (bin, args) = if let Some(folder) = &job.folder {
        let dir = target_folder(folder)?;
        let args = crate::media::download_args(
            job.input.trim(),
            job.format,
            job.quality,
            dir.to_str()
                .ok_or(crate::lang::t("Путь к папке не в UTF-8"))?,
        )?;
        std::fs::create_dir_all(&dir).map_err(|e| crate::tr!("Папка недоступна: {}", e))?;
        ("yt-dlp", args)
    } else {
        let src = Path::new(&job.input);
        if !src.is_absolute() || !src.is_file() {
            return Err(crate::lang::t("Файл не найден").into());
        }
        let dst = output(src, job.format)?;
        path = dst
            .to_str()
            .ok_or(crate::lang::t("Имя файла не в UTF-8"))?
            .to_owned();
        // Unfinished work never carries the final name.
        let name = dst.file_name().unwrap_or_default().to_string_lossy();
        let part = dst.with_file_name(format!(".{}-{name}", std::process::id()));
        partial = Some(part);
        duration = Linux
            .run(
                "ffprobe",
                &[
                    "-v",
                    "error",
                    "-protocol_whitelist",
                    "file",
                    "-show_entries",
                    "format=duration",
                    "-of",
                    "csv=p=0",
                    &job.input,
                ],
            )
            .await
            .ok()
            .and_then(|v| v.trim().parse::<f32>().ok())
            .unwrap_or(0.);
        (
            "ffmpeg",
            args(
                &job.input,
                partial.as_deref().and_then(Path::to_str).unwrap_or(&path),
                job.format,
                job.quality.min(2),
            ),
        )
    };
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        // yt-dlp starts ffmpeg itself; stopping has to reach both.
        .process_group(0)
        .spawn()
        .map_err(|_| crate::tr!("Установите {}", bin))?;
    let mut leftovers = Leftovers {
        group: child.id(),
        file: partial,
    };
    let mut lines =
        BufReader::new(child.stdout.take().ok_or(crate::lang::t("Нет вывода"))?).lines();
    let mut errors = child.stderr.take().ok_or(crate::lang::t("Нет вывода"))?;
    // Drained concurrently: a full stderr pipe would stall the tool.
    let errors = tokio::spawn(async move {
        let mut text = Vec::new();
        let mut part = [0u8; 4096];
        while let Ok(n @ 1..) = errors.read(&mut part).await {
            text.extend_from_slice(&part[..n]);
            // Only the end matters, and a broken file can produce endless messages.
            if text.len() > 128 * 1024 {
                text.drain(..text.len() - 64 * 1024);
            }
        }
        String::from_utf8_lossy(&text).into_owned()
    });
    let work = async {
        while let Some(line) = lines.next_line().await.map_err(|e| e.to_string())? {
            if download && let Some(file) = line.strip_prefix("FILE:") {
                path = file.into()
            }
            if let Some(p) = crate::media::progress_info(&line) {
                progress(p.fraction, p.speed, p.eta)
            }
            if duration > 0.
                && let Some(t) = line
                    .strip_prefix("out_time_us=")
                    .and_then(|v| v.parse::<f32>().ok())
            {
                progress((t / 1e6 / duration).clamp(0., 0.99), None, None)
            }
        }
        child.wait().await.map_err(|e| e.to_string())
    };
    let finished = tokio::select! {
        status = work => Some(status?),
        _ = cancelled => None,
    };
    if finished.is_none() {
        drop(leftovers);
        let _ = child.wait().await;
        return Err(crate::lang::t(STOPPED).into());
    }
    leftovers.group = None;
    if finished.is_some_and(|s| s.success()) {
        if let Some(part) = &leftovers.file {
            // A hard link, unlike a rename, never replaces a file that appeared meanwhile.
            std::fs::hard_link(part, &path)
                .or_else(|e| match e.kind() {
                    std::io::ErrorKind::AlreadyExists => Err(e),
                    _ => std::fs::rename(part, &path),
                })
                .map_err(|e| crate::tr!("Не удалось сохранить файл: {}", e))?;
        }
        if Path::new(&path).is_file() {
            return Ok(path);
        }
    }
    Err(format!(
        "{bin}: {}",
        reason(&errors.await.unwrap_or_default())
    ))
}

/// What has to go when a job ends early, including when NEXUS itself is closing.
struct Leftovers {
    group: Option<u32>,
    file: Option<PathBuf>,
}

impl Drop for Leftovers {
    fn drop(&mut self) {
        if let Some(id) = self.group {
            let _ = std::process::Command::new("kill")
                .args(["-KILL", "--", &format!("-{id}")])
                .stderr(Stdio::null())
                .status();
        }
        if let Some(file) = &self.file {
            let _ = std::fs::remove_file(file);
        }
    }
}

#[test]
fn safe_conversion() {
    let p = output(Path::new("/tmp/a b.mp4"), 3).unwrap();
    assert_eq!(p, Path::new("/tmp/a b-nexus.mp3"));
    let a = args("/tmp/a b.mp4", p.to_str().unwrap(), 3, 0);
    assert!(a.contains(&"-n".into()) && a.contains(&"320k".into()));
}

#[test]
fn folders_and_errors() {
    assert!(target_folder("Downloads").is_err());
    assert!(target_folder("").is_err());
    assert_eq!(target_folder("/tmp/a").unwrap(), Path::new("/tmp/a"));
    assert!(target_folder("~/a").unwrap().is_absolute());
    assert_eq!(reason("x\nERROR: Unsupported URL\n\n"), "Unsupported URL");
}

#[tokio::test]
async fn converts_odd_sizes_and_cleans_up() {
    if Linux.run("ffmpeg", &["-version"]).await.is_err() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("odd имя.gif");
    let src_text = src.to_str().unwrap().to_string();
    Linux
        .run(
            "ffmpeg",
            &[
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=101x75:duration=1",
                &src_text,
            ],
        )
        .await
        .unwrap();
    let job = |input: &Path| Job {
        input: input.to_str().unwrap().into(),
        format: 0,
        quality: 2,
        folder: None,
    };
    let out = run(job(&src), std::future::pending(), |_, _, _| {})
        .await
        .unwrap();
    assert!(std::fs::metadata(&out).unwrap().len() > 0);
    // The same file again, for example in another quality, gets its own name.
    let again = run(job(&src), std::future::pending(), |_, _, _| {})
        .await
        .unwrap();
    assert!(again.ends_with("-nexus-2.mp4") && Path::new(&out).is_file());

    let bad = dir.path().join("bad.mp4");
    std::fs::write(&bad, "not a video").unwrap();
    assert!(
        run(job(&bad), std::future::pending(), |_, _, _| {})
            .await
            .is_err()
    );
    assert!(!dir.path().join("bad-nexus.mp4").exists());

    let copy = dir.path().join("stop.gif");
    std::fs::copy(&src, &copy).unwrap();
    let stopped = run(job(&copy), std::future::ready(()), |_, _, _| {}).await;
    assert_eq!(stopped.unwrap_err(), STOPPED);
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|f| f.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.starts_with('.') || n.starts_with("stop-") || n.starts_with("bad-"))
        .collect();
    assert!(names.is_empty(), "{names:?}");
}

/// Regression: only yt-dlp was killed, and the ffmpeg it had started went on.
#[tokio::test]
async fn stopping_reaches_the_whole_group() {
    let mut child = Command::new("sh")
        .args(["-c", "sleep 60 & echo $!; wait"])
        .stdout(Stdio::piped())
        .process_group(0)
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let inner = lines.next_line().await.unwrap().unwrap();
    drop(Leftovers {
        group: child.id(),
        file: None,
    });
    child.wait().await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    let state = std::fs::read_to_string(format!("/proc/{inner}/stat")).unwrap_or_default();
    assert!(state.is_empty() || state.contains(") Z "), "{state}");
}

#[test]
fn thumbnail_data_is_checked() {
    let good = b"P7\nWIDTH 2\nHEIGHT 1\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n12345678";
    let t = parse_pam(good).unwrap();
    assert_eq!((t.width, t.height, t.rgba.len()), (2, 1, 8));
    assert!(
        parse_pam(&good[..good.len() - 1]).is_none(),
        "не хватает байта"
    );
    assert!(parse_pam(b"").is_none());
    let huge = b"P7\nWIDTH 4294967295\nHEIGHT 4294967295\nDEPTH 4\nENDHDR\n";
    assert!(parse_pam(huge).is_none());
}
