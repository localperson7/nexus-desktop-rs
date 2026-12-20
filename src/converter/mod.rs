use crate::actions::{Linux, Result, Runner};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
};

pub(crate) fn output(path: &Path, format: usize) -> Result<PathBuf> {
    let ext = [
        "mp4", "webm", "gif", "mp3", "wav", "flac", "png", "jpg", "webp",
    ]
    .get(format)
    .ok_or("Формат")?;
    let mut name = path.file_stem().ok_or("Имя файла")?.to_owned();
    name.push(format!("-nexus.{ext}"));
    Ok(path.with_file_name(name))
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
pub async fn picker() -> Result<String> {
    let mut last = String::new();
    for (bin, arg) in [
        ("zenity", "--file-selection"),
        ("kdialog", "--getopenfilename"),
    ] {
        match Command::new(bin).arg(arg).output().await {
            Ok(o) if o.status.success() => {
                return Ok(String::from_utf8_lossy(&o.stdout).trim_end().into());
            }
            Ok(_) => return Err("Выбор отменён".into()),
            Err(_) => last = "Укажите путь вручную или установите zenity / kdialog".into(),
        }
    }
    Err(last)
}
pub async fn dir_picker() -> Result<String> {
    let mut last = String::new();
    for (bin, args) in [
        ("zenity", &["--file-selection", "--directory"][..]),
        ("kdialog", &["--getexistingdirectory"][..]),
    ] {
        match Command::new(bin).args(args).output().await {
            Ok(o) if o.status.success() => {
                return Ok(String::from_utf8_lossy(&o.stdout).trim_end().into());
            }
            Ok(_) => return Err("Выбор папки отменён".into()),
            Err(_) => last = "Укажите папку вручную или установите zenity / kdialog".into(),
        }
    }
    Err(last)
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

pub async fn run(
    download: bool,
    input: String,
    f: usize,
    q: usize,
    custom_dir: Option<String>,
    progress: impl Fn(f32, Option<String>, Option<String>),
) -> Result<String> {
    let mut duration = 0.;
    let mut path = String::new();
    let (bin, args) = if download {
        let dir = custom_dir
            .map(|d| d.trim().to_string())
            .filter(|d| !d.is_empty() && !d.starts_with('~'))
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| PathBuf::from(futures_fallback_dir()));
        let dir = if dir.as_os_str().is_empty() {
            let home = Linux
                .run("xdg-user-dir", &["DOWNLOAD"])
                .await
                .ok()
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Downloads")))
                .ok_or("Не найдены Загрузки")?;
            home.join("NEXUS Media")
        } else {
            dir
        };
        let args = crate::media::download_args(&input, f, q, dir.to_str().ok_or("Путь")?)?;
        Linux.run("ffmpeg", &["-version"]).await?;
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        ("yt-dlp", args)
    } else {
        let src = Path::new(&input);
        if !src.is_absolute() || !src.is_file() {
            return Err("Укажите полный путь к файлу".into());
        }
        let dst = output(src, f)?;
        if dst.exists() {
            return Err("Результат уже существует. Переименуйте его.".into());
        }
        path = dst.to_string_lossy().into_owned();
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
                    &input,
                ],
            )
            .await
            .ok()
            .and_then(|v| v.trim().parse::<f32>().ok())
            .unwrap_or(0.);
        ("ffmpeg", args(&input, &path, f, q.min(2)))
    };
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("{bin}: {e}"))?;
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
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
    if !child.wait().await.map_err(|e| e.to_string())?.success() || !Path::new(&path).is_file() {
        return Err(format!(
            "{bin}: проверьте источник, формат и кодеки. Возможен неполный файл."
        ));
    }
    Ok(path)
}

fn futures_fallback_dir() -> String {
    String::new()
}
#[test]
fn safe_conversion() {
    let p = output(Path::new("/tmp/a b.mp4"), 3).unwrap();
    assert_eq!(p, Path::new("/tmp/a b-nexus.mp3"));
    let a = args("/tmp/a b.mp4", p.to_str().unwrap(), 3, 0);
    assert!(a.contains(&"-n".into()) && a.contains(&"320k".into()));
}
