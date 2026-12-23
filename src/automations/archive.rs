//! What is inside an archive, without unpacking it. Nothing is written to disk and no file of the
//! archive is opened: only names and declared sizes are read, within fixed limits.
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Rows kept for the screen.
pub const SHOWN: usize = 100;
/// Rows kept for paths that lead outside; these stand first.
const FLAGGED: usize = 20;
const MAX_ENTRIES: u64 = 50_000;
/// A packed tar has to be unpacked in passing to find its names. This much of it at most.
const MAX_STREAM: u64 = 4 << 30;
const MAX_TIME: Duration = Duration::from_secs(8);
/// Long names and extended headers. Real ones are far shorter.
const MAX_META: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    pub size: u64,
    /// Unpacked carelessly, it would land outside the chosen folder.
    pub outside: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Listing {
    pub items: Vec<Item>,
    pub files: u64,
    /// Declared size of everything together.
    pub total: u64,
    pub outside: u64,
    /// A limit was reached or the end is damaged: this is only the beginning.
    pub partial: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Problem {
    Io(String),
    /// Not an archive of a known kind.
    Unknown,
    Missing(&'static str),
    Stopped,
}

impl From<io::Error> for Problem {
    fn from(e: io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&match self {
            Self::Io(e) => crate::tr!("Архив не читается: {}", e),
            Self::Unknown => crate::lang::t("Это не zip и не tar, или файл повреждён").into(),
            Self::Missing(tool) => crate::tr!("Не найден {}", tool),
            Self::Stopped => crate::lang::t("Просмотр остановлен").into(),
        })
    }
}

/// Whether the name promises an archive that can be looked into.
pub fn offered(name: &str) -> bool {
    const KINDS: [&str; 10] = [
        ".zip", ".tar", ".tar.gz", ".tgz", ".tar.xz", ".txz", ".tar.zst", ".tzst", ".tar.bz2",
        ".tbz2",
    ];
    let name = name.to_lowercase();
    KINDS.iter().any(|kind| name.ends_with(kind))
}

/// A name that cannot pretend to be another one: signs that turn the line around, break it or
/// are not seen at all are replaced.
pub fn readable(name: &str) -> String {
    name.chars()
        .take(1024)
        .map(|c| match c {
            '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2069}'
            | '\u{061C}'
            | '\u{FEFF}' => '\u{FFFD}',
            c if c.is_control() => '\u{FFFD}',
            c => c,
        })
        .collect()
}

/// A path from the root of the disk, of this system or of Windows.
fn rooted(name: &str) -> bool {
    let bytes = name.as_bytes();
    name.starts_with(['/', '\\'])
        || (bytes.len() > 1 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic())
}

/// More steps up than down at any point of the way.
fn climbs(name: &str) -> bool {
    let mut depth = 0i64;
    name.split(['/', '\\']).any(|step| {
        depth += match step {
            "" | "." => 0,
            ".." => -1,
            _ => 1,
        };
        depth < 0
    })
}

fn leads_outside(name: &str) -> bool {
    rooted(name) || climbs(name)
}

/// The target of a symbolic link is counted from the folder that holds the link.
fn link_leads_outside(name: &str, target: &str) -> bool {
    let folder = name.rsplit_once('/').map_or("", |(folder, _)| folder);
    rooted(target) || climbs(&format!("{folder}/{target}"))
}

impl Listing {
    fn add(&mut self, name: &str, size: u64, folder: bool, outside: bool, flagged: &mut Vec<Item>) {
        if !folder {
            self.files += 1;
            self.total = self.total.saturating_add(size);
        }
        self.outside += u64::from(outside);
        let (rows, room) = if outside {
            (flagged, FLAGGED)
        } else if folder {
            return;
        } else {
            (&mut self.items, SHOWN)
        };
        if rows.len() < room {
            rows.push(Item {
                name: readable(name),
                size,
                outside,
            });
        }
    }

    fn finish(mut self, mut flagged: Vec<Item>) -> Self {
        flagged.append(&mut self.items);
        flagged.truncate(SHOWN);
        self.items = flagged;
        self
    }
}

/// Reads the list of files. Blocks; `stop` ends the work early.
pub fn list(path: &Path, stop: &AtomicBool) -> Result<Listing, Problem> {
    // A pipe or a device could wait for ever or never end.
    if !std::fs::metadata(path)?.is_file() {
        return Err(Problem::Unknown);
    }
    let mut file = File::open(path)?;
    let mut head = Vec::new();
    file.by_ref().take(6).read_to_end(&mut head)?;
    file.rewind()?;
    let tool: Option<(&'static str, &[&str])> = match head.as_slice() {
        [b'P', b'K', 3 | 5, 4 | 6, ..] => return zip(file, stop),
        [0x1f, 0x8b, ..] => Some(("gzip", &["-dcq"])),
        [0xfd, b'7', b'z', b'X', b'Z', 0] => {
            Some(("xz", &["-dcq", "--memlimit-decompress=512MiB"]))
        }
        [0x28, 0xb5, 0x2f, 0xfd, ..] => Some(("zstd", &["-dcq"])),
        [b'B', b'Z', b'h', ..] => Some(("bzip2", &["-dcq"])),
        _ => None,
    };
    let source = match tool {
        None => Source::Plain(file.metadata()?.len(), BufReader::new(file)),
        Some((name, args)) => {
            // The archive is given as an open file, so its name is never an argument.
            let mut child = Command::new(name)
                .args(args)
                .stdin(file)
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| match e.kind() {
                    io::ErrorKind::NotFound => Problem::Missing(name),
                    _ => e.into(),
                })?;
            let out = child.stdout.take().ok_or(Problem::Unknown)?;
            Source::Packed {
                out: BufReader::new(out),
                _tool: Unpacker(child),
            }
        }
    };
    tar(Bounded {
        source,
        at: 0,
        until: Instant::now() + MAX_TIME,
        stop,
    })
}

/// Ends the helper program together with the listing.
struct Unpacker(Child);
impl Drop for Unpacker {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

enum Source {
    Plain(u64, BufReader<File>),
    Packed {
        out: BufReader<ChildStdout>,
        _tool: Unpacker,
    },
}

struct Bounded<'a> {
    source: Source,
    at: u64,
    until: Instant,
    stop: &'a AtomicBool,
}

impl Bounded<'_> {
    fn open(&self) -> bool {
        self.at < MAX_STREAM && Instant::now() < self.until && !self.stop.load(Ordering::Relaxed)
    }

    /// `None` at the end, at a limit, or when reading fails.
    fn take(&mut self, size: u64) -> Option<Vec<u8>> {
        if !self.open() {
            return None;
        }
        let mut data = Vec::new();
        match &mut self.source {
            Source::Plain(_, r) => r.take(size).read_to_end(&mut data).ok()?,
            Source::Packed { out, .. } => {
                self.at += size;
                out.take(size).read_to_end(&mut data).ok()?
            }
        };
        (data.len() as u64 == size).then_some(data)
    }

    fn skip(&mut self, size: u64) -> bool {
        if let Source::Plain(length, r) = &mut self.source {
            let place = r.stream_position().ok().and_then(|p| p.checked_add(size));
            return place.is_some_and(|p| p <= *length)
                && size.try_into().is_ok_and(|n| r.seek_relative(n).is_ok());
        }
        let mut left = size;
        while left > 0 && self.open() {
            let step = left.min(1 << 20);
            let Source::Packed { out, .. } = &mut self.source else {
                return false;
            };
            match io::copy(&mut out.take(step), &mut io::sink()) {
                Ok(n) if n == step => {}
                _ => return false,
            }
            self.at += step;
            left -= step;
        }
        left == 0
    }
}

fn number(field: &[u8]) -> Option<u64> {
    // Sizes from 8 GB up are written as a binary number with the first bit set.
    if field.first()? & 0x80 != 0 {
        let (high, low) = field.split_at(field.len() - 8);
        if high[0] != 0x80 || high[1..].iter().any(|b| *b != 0) {
            return None;
        }
        return Some(u64::from_be_bytes(low.try_into().ok()?));
    }
    let text = std::str::from_utf8(field).ok()?;
    let text = text.trim_matches(|c| c == ' ' || c == '\0');
    if text.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(text, 8).ok()
}

fn text(field: &[u8]) -> String {
    let end = field.iter().position(|b| *b == 0).unwrap_or(field.len());
    String::from_utf8_lossy(&field[..end]).into_owned()
}

/// `length key=value\n` records of an extended header.
fn extended(mut data: &[u8], mut found: impl FnMut(&str, &str)) {
    while let Some(space) = data.iter().take(20).position(|b| *b == b' ') {
        let length: Option<usize> = std::str::from_utf8(&data[..space])
            .ok()
            .and_then(|n| n.parse().ok());
        let Some(record) = length
            .filter(|n| *n > space + 1)
            .and_then(|n| data.get(space + 1..n))
        else {
            return;
        };
        let line = String::from_utf8_lossy(record);
        if let Some((key, value)) = line.trim_end_matches('\n').split_once('=') {
            found(key, value);
        }
        data = &data[space + 1 + record.len()..];
    }
}

/// The control sum that stands in every header of a tar.
fn sound(header: &[u8]) -> bool {
    let sum: u64 = header
        .iter()
        .enumerate()
        .map(|(i, b)| u64::from(if (148..156).contains(&i) { b' ' } else { *b }))
        .sum();
    number(&header[148..156]) == Some(sum)
}

fn tar(mut from: Bounded) -> Result<Listing, Problem> {
    let mut out = Listing::default();
    let mut flagged = Vec::new();
    let (mut name, mut link, mut long) = (None::<String>, None::<String>, None::<u64>);
    let mut seen = 0u64;
    // Leaving the loop early means that only the beginning is known.
    out.partial = loop {
        let Some(h) = from.take(512) else {
            break true;
        };
        if h.iter().all(|b| *b == 0) {
            seen += 1;
            break false;
        }
        if seen >= MAX_ENTRIES || !sound(&h) {
            break true;
        }
        seen += 1;
        let kind = h[156];
        let Some(size) = number(&h[124..136]) else {
            break true;
        };
        let padded = |n: u64| n.checked_next_multiple_of(512);
        if matches!(kind, b'L' | b'K' | b'x') {
            let data = (size <= MAX_META)
                .then(|| from.take(padded(size)?))
                .flatten();
            let Some(data) = data else {
                break true;
            };
            let data = &data[..size as usize];
            match kind {
                b'L' => name = Some(text(data)),
                b'K' => link = Some(text(data)),
                _ => extended(data, |key, value| match key {
                    "path" => name = Some(value.into()),
                    "linkpath" => link = Some(value.into()),
                    "size" => long = value.parse().ok(),
                    _ => {}
                }),
            }
            continue;
        }
        let size = long.take().unwrap_or(size);
        if kind != b'g' {
            let short = || {
                let (name, prefix) = (text(&h[..100]), text(&h[345..500]));
                if &h[257..263] == b"ustar\0" && !prefix.is_empty() {
                    format!("{prefix}/{name}")
                } else {
                    name
                }
            };
            let name = name.take().unwrap_or_else(short);
            let target = link.take().unwrap_or_else(|| text(&h[157..257]));
            let outside = leads_outside(&name)
                || match kind {
                    b'2' => link_leads_outside(&name, &target),
                    // A hard link is counted from the root of the archive.
                    b'1' => leads_outside(&target),
                    _ => false,
                };
            let folder = kind == b'5' || name.ends_with('/');
            let own = if matches!(kind, b'1'..=b'6') { 0 } else { size };
            // A sparse file declares its real length elsewhere.
            let own = if kind == b'S' {
                number(&h[483..495]).unwrap_or(own)
            } else {
                own
            };
            out.add(&name, own, folder, outside, &mut flagged);
        }
        let mut more = kind == b'S' && h[482] == 1;
        while more {
            match from.take(512) {
                Some(block) => more = block[504] == 1,
                None => break,
            }
        }
        // Links and folders carry no data, whatever their header says.
        let data = if matches!(kind, b'1'..=b'6') { 0 } else { size };
        if more || !padded(data).is_some_and(|n| from.skip(n)) {
            break true;
        }
    };
    if from.stop.load(Ordering::Relaxed) {
        return Err(Problem::Stopped);
    }
    if seen == 0 {
        return Err(Problem::Unknown);
    }
    Ok(out.finish(flagged))
}

/// Old Windows archivers write Russian names in this code page.
fn cp866(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| match b {
            0x80..=0xAF => char::from_u32(0x410 + u32::from(b - 0x80)),
            0xE0..=0xEF => char::from_u32(0x440 + u32::from(b - 0xE0)),
            0xF0 => Some('Ё'),
            0xF1 => Some('ё'),
            0xF9..=0xFB | 0xFD..=0xFF | 0xB0..=0xDF | 0xF2..=0xF8 | 0xFC => None,
            _ => Some(char::from(*b)),
        })
        .map(|c| c.unwrap_or('\u{FFFD}'))
        .collect()
}

fn u16_at(data: &[u8], at: usize) -> u64 {
    u64::from(u16::from_le_bytes([data[at], data[at + 1]]))
}
fn u32_at(data: &[u8], at: usize) -> u64 {
    u16_at(data, at) | u16_at(data, at + 2) << 16
}
fn u64_at(data: &[u8], at: usize) -> u64 {
    u32_at(data, at) | u32_at(data, at + 4) << 32
}

/// Reads the table of contents at the end of the file; the packed data is never touched.
fn zip(mut file: File, stop: &AtomicBool) -> Result<Listing, Problem> {
    const END: usize = 22;
    let length = file.metadata()?.len();
    let start = length.saturating_sub(END as u64 + 0xFFFF);
    file.seek(SeekFrom::Start(start))?;
    let mut tail = Vec::new();
    file.by_ref()
        .take(END as u64 + 0xFFFF)
        .read_to_end(&mut tail)?;
    let end = (0..tail.len().saturating_sub(END - 1))
        .rev()
        .find(|&i| {
            tail[i..].starts_with(b"PK\x05\x06")
                && i + END + u16_at(&tail, i + 20) as usize <= tail.len()
        })
        .ok_or(Problem::Unknown)?;
    let e = &tail[end..];
    let (mut count, mut size, mut place) = (u16_at(e, 10), u32_at(e, 12), u32_at(e, 16));
    let mut table_end = start + end as u64;
    // Large archives keep the real numbers in a second record.
    if (count == 0xFFFF || size == 0xFFFF_FFFF || place == 0xFFFF_FFFF)
        && let Some(locator) = end.checked_sub(20).map(|i| &tail[i..end])
        && locator.starts_with(b"PK\x06\x07")
    {
        let at = u64_at(locator, 8);
        let mut record = [0u8; 56];
        file.seek(SeekFrom::Start(at))?;
        file.read_exact(&mut record).map_err(|_| Problem::Unknown)?;
        if !record.starts_with(b"PK\x06\x06") {
            return Err(Problem::Unknown);
        }
        (count, size, place) = (
            u64_at(&record, 32),
            u64_at(&record, 40),
            u64_at(&record, 48),
        );
        table_end = at;
    }
    // Something may stand before the archive, for example a program that unpacks it.
    let real = table_end.checked_sub(size).ok_or(Problem::Unknown)?;
    let shift = real.checked_sub(place).ok_or(Problem::Unknown)?;
    file.seek(SeekFrom::Start(place + shift))?;
    let mut table = BufReader::new(file).take(size);
    let mut out = Listing::default();
    let mut flagged = Vec::new();
    let until = Instant::now() + MAX_TIME;
    let mut seen = 0;
    while seen < count.min(MAX_ENTRIES) && Instant::now() < until {
        if stop.load(Ordering::Relaxed) {
            return Err(Problem::Stopped);
        }
        let mut h = [0u8; 46];
        if table.read_exact(&mut h).is_err() || !h.starts_with(b"PK\x01\x02") {
            break;
        }
        let mut variable = |n: u64| {
            let mut data = vec![0u8; n as usize];
            table.read_exact(&mut data).map(|()| data)
        };
        let (Ok(name), Ok(extra), Ok(_)) = (
            variable(u16_at(&h, 28)),
            variable(u16_at(&h, 30)),
            variable(u16_at(&h, 32)),
        ) else {
            break;
        };
        seen += 1;
        let mut size = u32_at(&h, 24);
        if size == 0xFFFF_FFFF {
            let mut rest = extra.as_slice();
            while rest.len() >= 4 {
                let (id, length) = (u16_at(rest, 0), u16_at(rest, 2) as usize);
                let Some(body) = rest.get(4..4 + length) else {
                    break;
                };
                if id == 1 && length >= 8 {
                    size = u64_at(body, 0);
                }
                rest = &rest[4 + length..];
            }
        }
        let name = String::from_utf8(name).unwrap_or_else(|e| cp866(e.as_bytes()));
        let folder = name.ends_with(['/', '\\']);
        out.add(&name, size, folder, leads_outside(&name), &mut flagged);
    }
    out.partial = seen < count;
    Ok(out.finish(flagged))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn header(name: &str, kind: u8, size: u64, link: &str) -> Vec<u8> {
        let mut h = vec![0u8; 512];
        h[..name.len()].copy_from_slice(name.as_bytes());
        if size < 1 << 33 {
            h[124..135].copy_from_slice(format!("{size:011o}").as_bytes());
        } else {
            h[124] = 0x80;
            h[128..136].copy_from_slice(&size.to_be_bytes());
        }
        h[156] = kind;
        h[157..157 + link.len()].copy_from_slice(link.as_bytes());
        h[257..263].copy_from_slice(b"ustar\0");
        seal(&mut h);
        h
    }

    fn seal(h: &mut [u8]) {
        h[148..156].fill(b' ');
        let sum: u32 = h.iter().map(|b| u32::from(*b)).sum();
        h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    }

    fn entry(name: &str, kind: u8, data: &[u8]) -> Vec<u8> {
        let mut out = header(name, kind, data.len() as u64, "");
        out.extend(data);
        out.resize(out.len().next_multiple_of(512), 0);
        out
    }

    fn look(bytes: &[u8]) -> Result<Listing, Problem> {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(bytes).unwrap();
        list(file.path(), &AtomicBool::new(false))
    }

    fn names(l: &Listing) -> Vec<(&str, u64, bool)> {
        l.items
            .iter()
            .map(|i| (i.name.as_str(), i.size, i.outside))
            .collect()
    }

    /// Name, bytes of the name when it is not UTF-8, declared size, extra field.
    fn zipped(entries: &[(&[u8], u32, Vec<u8>)], count: Option<u16>) -> Vec<u8> {
        let mut table = Vec::new();
        for (name, size, extra) in entries {
            let mut h = vec![0u8; 46];
            h[..4].copy_from_slice(b"PK\x01\x02");
            h[24..28].copy_from_slice(&size.to_le_bytes());
            h[28..30].copy_from_slice(&(name.len() as u16).to_le_bytes());
            h[30..32].copy_from_slice(&(extra.len() as u16).to_le_bytes());
            table.extend(h);
            table.extend(*name);
            table.extend(extra);
        }
        let mut out = b"PK\x03\x04 packed data".to_vec();
        let place = out.len() as u32;
        out.extend(&table);
        out.extend(b"PK\x05\x06\0\0\0\0");
        let count = count.unwrap_or(entries.len() as u16).to_le_bytes();
        out.extend([count, count].concat());
        out.extend((table.len() as u32).to_le_bytes());
        out.extend(place.to_le_bytes());
        out.extend([0, 0]);
        out
    }

    #[test]
    fn tar_names_sizes_and_long_headers() {
        let long = format!("{}/конец.txt", "д".repeat(90));
        let mut tar = entry("папка/", b'5', b"");
        tar.extend(entry("папка/a.txt", b'0', b"hello"));
        tar.extend(entry("././@LongLink", b'L', format!("{long}\0").as_bytes()));
        tar.extend(entry("short", b'0', &[7; 700]));
        tar.extend(entry("pax", b'x', b"18 path=\xd0\xb8\xd0\xbc\xd1\x8f.md\n"));
        tar.extend(entry("other", b'0', b"12"));
        tar.resize(tar.len() + 1024, 0);
        let l = look(&tar).unwrap();
        assert_eq!((l.files, l.total, l.partial, l.outside), (3, 707, false, 0));
        assert_eq!(
            names(&l),
            [
                ("папка/a.txt", 5, false),
                (&long, 700, false),
                ("имя.md", 2, false)
            ]
        );
    }

    #[test]
    fn packed_tar_goes_through_the_system_tools() {
        let mut tar = entry("a.txt", b'0', &[1; 3000]);
        tar.extend(entry("b.txt", b'0', b"b"));
        tar.resize(tar.len() + 1024, 0);
        for tool in ["gzip", "xz", "zstd", "bzip2"] {
            let Ok(mut child) = Command::new(tool)
                .arg("-cq")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
            else {
                continue;
            };
            child.stdin.take().unwrap().write_all(&tar).unwrap();
            let packed = child.wait_with_output().unwrap().stdout;
            let l = look(&packed).unwrap();
            assert_eq!((l.files, l.total, l.partial), (2, 3001, false), "{tool}");
            let l = look(&packed[..packed.len() - 12]);
            assert!(
                l.is_ok_and(|l| l.files <= 2) || tool != "gzip",
                "{tool}: обрезан"
            );
        }
    }

    #[test]
    fn paths_that_leave_the_folder_come_first() {
        for (name, out) in [
            ("a/../b", false),
            ("a/../../b", true),
            ("/etc/passwd", true),
            ("..\\evil.exe", true),
            ("C:\\Windows\\x", true),
            ("...", false),
            ("a/..b/c", false),
        ] {
            assert_eq!(leads_outside(name), out, "{name}");
        }
        assert!(!link_leads_outside("usr/lib/x.so", "../lib64/x.so"));
        assert!(!link_leads_outside("x.so", "x.so.1"));
        assert!(link_leads_outside("usr/x", "../../y"));
        assert!(link_leads_outside("usr/x", "/etc"));

        let mut tar = entry("ok.txt", b'0', b"1");
        tar.extend(header("link", b'2', 0, "../../home"));
        tar.extend(entry("../../.bashrc", b'0', b"rm"));
        tar.resize(tar.len() + 1024, 0);
        let l = look(&tar).unwrap();
        assert_eq!(l.outside, 2);
        assert_eq!(
            names(&l),
            [
                ("link", 0, true),
                ("../../.bashrc", 2, true),
                ("ok.txt", 1, false)
            ]
        );
    }

    #[test]
    fn zip_table_is_enough() {
        // «Отчёт.txt» as old Windows archivers write it.
        let old = b"\x8e\xe2\xe7\xf1\xe2.txt";
        let mut big = vec![1, 0, 8, 0];
        big.extend((5u64 << 40).to_le_bytes());
        let zip = zipped(
            &[
                ("папка/".as_bytes(), 0, vec![]),
                (old, 10, vec![]),
                (b"bomb.bin", u32::MAX, big),
                (b"../up.txt", 1, vec![]),
            ],
            None,
        );
        let l = look(&zip).unwrap();
        assert_eq!((l.files, l.outside, l.partial), (3, 1, false));
        assert_eq!(l.total, (5 << 40) + 11);
        assert_eq!(
            names(&l)[..2],
            [("../up.txt", 1, true), ("Отчёт.txt", 10, false)]
        );

        // A program in front of the archive and a comment behind it.
        let mut sfx = b"PK\x03\x04 and a program".to_vec();
        sfx.extend(&zip);
        let last = sfx.len();
        sfx[last - 2] = 5;
        sfx.extend(b"hello");
        assert_eq!(look(&sfx).unwrap().files, 3);

        let lying = zipped(&[(b"a", 1, vec![])], Some(900));
        let l = look(&lying).unwrap();
        assert!(l.partial && l.files == 1);
        assert_eq!(look(&zip[..zip.len() - 30]), Err(Problem::Unknown));
    }

    #[test]
    fn zip64_record_holds_the_real_numbers() {
        let plain = zipped(&[(b"a.txt", 3, vec![]), (b"b.txt", 4, vec![])], None);
        let end = plain.len() - 22;
        let (size, place) = (u32_at(&plain, end + 12), u32_at(&plain, end + 16));
        let mut zip = plain[..end].to_vec();
        let record = zip.len() as u64;
        let mut r = vec![0u8; 56];
        r[..4].copy_from_slice(b"PK\x06\x06");
        r[32..40].copy_from_slice(&2u64.to_le_bytes());
        r[40..48].copy_from_slice(&size.to_le_bytes());
        r[48..56].copy_from_slice(&place.to_le_bytes());
        zip.extend(r);
        zip.extend(b"PK\x06\x07\0\0\0\0");
        zip.extend(record.to_le_bytes());
        zip.extend(1u32.to_le_bytes());
        zip.extend(b"PK\x05\x06\0\0\0\0");
        zip.extend([0xFF; 12]);
        zip.extend([0, 0]);
        let l = look(&zip).unwrap();
        assert_eq!((l.files, l.total, l.partial), (2, 7, false));
    }

    #[test]
    fn a_bomb_costs_neither_memory_nor_time() {
        let started = Instant::now();
        // Terabytes are declared, nothing follows.
        let l = look(&header("huge", b'0', 9 << 40, "")).unwrap();
        assert_eq!((l.total, l.partial), (9 << 40, true));
        // A name of a gigabyte is not read.
        let l = look(&header("././@LongLink", b'L', 1 << 30, "")).unwrap();
        assert!(l.partial && l.files == 0);
        // More files than are counted, and no more rows than are shown.
        let one = entry("f", b'0', b"");
        let l = look(&one.repeat(MAX_ENTRIES as usize + 5)).unwrap();
        assert!(l.partial);
        assert_eq!((l.files, l.items.len()), (MAX_ENTRIES, SHOWN));
        assert!(started.elapsed() < Duration::from_secs(8));
    }

    #[test]
    fn anything_else_is_refused_and_names_cannot_lie() {
        for junk in [
            &b""[..],
            b"PK",
            b"PK\x03\x04",
            &[1; 2000],
            b"\x1f\x8b broken",
        ] {
            assert!(matches!(look(junk), Err(Problem::Unknown)), "{junk:?}");
        }
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            list(dir.path(), &AtomicBool::new(false)),
            Err(Problem::Unknown)
        );
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(&entry("a", b'0', b"")).unwrap();
        assert_eq!(
            list(file.path(), &AtomicBool::new(true)),
            Err(Problem::Stopped)
        );
        assert_eq!(
            readable("cat\u{202E}gpj.exe\n"),
            "cat\u{FFFD}gpj.exe\u{FFFD}"
        );
        assert!(offered("Фото.ZIP") && offered("a.tar.zst") && !offered("a.docx"));
        let mut tar = entry("other", b'0', b"");
        tar[0] = b'x';
        assert_eq!(look(&tar), Err(Problem::Unknown), "контрольная сумма");
        seal(&mut tar[..512]);
        assert!(look(&tar).is_ok());
    }
}
