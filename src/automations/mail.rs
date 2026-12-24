//! Read-only IMAP lookup of sign-in codes in unread mail.
//!
//! `curl -X "UID FETCH …"` returns only the first literal (the headers), so the message body
//! never arrived. This client speaks the four commands it needs and opens the mailbox with
//! EXAMINE, which cannot change the unread state.

use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};

const HOST: &str = "imap.gmail.com";
/// The only failure that says nothing about the account.
pub const OFFLINE: &str = "Нет соединения с Gmail";
const MAX_BODY: usize = 24 * 1024;

/// Messages read in one check, so a flood of mail cannot stall the watcher.
const MAX_MESSAGES: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct News {
    /// Highest message number seen; pass it to the next check.
    pub last: u32,
    /// Texts of unread messages above `after`, newest first.
    pub texts: Vec<String>,
}

/// Unread messages newer than `after`. With `None` only the current position is returned:
/// what arrived before Untitled Desktop started watching is stale.
pub async fn unread_since(email: &str, password: &str, after: Option<u32>) -> Result<News, String> {
    let work = async {
        let tcp = tokio::net::TcpStream::connect((HOST, 993))
            .await
            .map_err(|_| crate::lang::t(OFFLINE))?;
        let tls = native_tls::TlsConnector::new()
            .map_err(|_| crate::lang::t("Не удалось включить TLS"))?;
        let stream = tokio_native_tls::TlsConnector::from(tls)
            .connect(HOST, tcp)
            .await
            .map_err(|_| crate::lang::t("Не удалось проверить сертификат Gmail"))?;
        fetch(stream, email, password, after).await
    };
    tokio::time::timeout(Duration::from_secs(15), work)
        .await
        .map_err(|_| crate::lang::t("Gmail не отвечает"))?
}

struct Imap<S> {
    stream: BufReader<S>,
    tag: u32,
}

impl<S: AsyncRead + AsyncWrite + Unpin> Imap<S> {
    /// One response line; literals are appended in place so callers see plain text.
    async fn line(&mut self) -> Result<String, String> {
        const LOST: &str = "Соединение с почтой прервано";
        let mut out = Vec::new();
        loop {
            let start = out.len();
            let n = (&mut self.stream)
                .take(64 * 1024)
                .read_until(b'\n', &mut out)
                .await
                .map_err(|_| crate::lang::t(LOST))?;
            if n == 0 {
                return Err(crate::lang::t(LOST).into());
            }
            let Some(size) = literal_size(&out[start..]) else {
                break;
            };
            if size > MAX_BODY * 2 {
                return Err(crate::lang::t("Письмо слишком большое").into());
            }
            let from = out.len();
            out.resize(from + size, 0);
            self.stream
                .read_exact(&mut out[from..])
                .await
                .map_err(|_| crate::lang::t(LOST))?;
        }
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    async fn command(&mut self, command: &str) -> Result<Vec<String>, String> {
        self.tag += 1;
        let tag = format!("n{} ", self.tag);
        self.stream
            .get_mut()
            .write_all(format!("{tag}{command}\r\n").as_bytes())
            .await
            .map_err(|_| crate::lang::t("Соединение с почтой прервано"))?;
        let mut lines = Vec::new();
        loop {
            let line = self.line().await?;
            if let Some(status) = line.strip_prefix(&tag) {
                return if status.starts_with("OK") {
                    Ok(lines)
                } else {
                    Err(crate::lang::t("Почтовый сервер отклонил запрос").into())
                };
            }
            lines.push(line);
        }
    }
}

fn literal_size(line: &[u8]) -> Option<usize> {
    let line = line.trim_ascii_end().strip_suffix(b"}")?;
    let open = line.iter().rposition(|b| *b == b'{')?;
    std::str::from_utf8(&line[open + 1..]).ok()?.parse().ok()
}

fn quote(text: &str) -> Result<String, String> {
    if text.is_empty() || text.chars().any(char::is_control) {
        return Err(crate::lang::t("Проверьте адрес и пароль приложения").into());
    }
    Ok(format!(
        "\"{}\"",
        text.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

async fn fetch(
    stream: impl AsyncRead + AsyncWrite + Unpin,
    email: &str,
    password: &str,
    after: Option<u32>,
) -> Result<News, String> {
    let login = format!(
        "LOGIN {} {}",
        quote(email.trim())?,
        quote(&password.replace(' ', ""))?
    );
    let mut imap = Imap {
        stream: BufReader::new(stream),
        tag: 0,
    };
    imap.line().await?;
    imap.command(&login)
        .await
        .map_err(|_| crate::lang::t("Gmail не принял адрес или пароль приложения"))?;
    let next = imap
        .command("EXAMINE INBOX")
        .await?
        .iter()
        .find_map(|l| {
            let (_, rest) = l.split_once("[UIDNEXT ")?;
            rest.split_once(']')?.0.trim().parse::<u32>().ok()
        })
        .ok_or(crate::lang::t("Gmail не сообщил номер последнего письма"))?;
    let mut last = next.saturating_sub(1);
    let mut texts = Vec::new();
    if let Some(after) = after {
        // `n:*` always matches the newest message, even when its number is below `n`.
        let mut uids: Vec<u32> = imap
            .command(&format!(
                "UID SEARCH UID {}:* UNSEEN",
                after.saturating_add(1)
            ))
            .await?
            .iter()
            .filter_map(|l| l.strip_prefix("* SEARCH"))
            .flat_map(str::split_whitespace)
            .filter_map(|uid| uid.parse().ok())
            .filter(|uid| *uid > after)
            .collect();
        uids.sort_unstable_by(|a, b| b.cmp(a));
        last = last.max(after).max(uids.first().copied().unwrap_or(0));
        for uid in uids.into_iter().take(MAX_MESSAGES) {
            let raw = imap
                .command(&format!(
                    "UID FETCH {uid} (BODY.PEEK[HEADER.FIELDS (SUBJECT CONTENT-TRANSFER-ENCODING)] BODY.PEEK[TEXT]<0.{MAX_BODY}>)"
                ))
                .await?
                .concat();
            texts.push(readable_text(&raw));
        }
    }
    let _ = imap.command("LOGOUT").await;
    Ok(News { last, texts })
}

fn base64(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for b in text.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

fn quoted_printable(text: &str) -> Vec<u8> {
    let raw = text.replace("=\r\n", "").replace("=\n", "").into_bytes();
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        let hex = raw
            .get(i + 1..i + 3)
            .filter(|_| raw[i] == b'=')
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(hex.unwrap_or(raw[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    out
}

/// Decodes `=?UTF-8?B?…?=` and `=?UTF-8?Q?…?=` words in headers.
fn decode_words(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, word)) = rest.split_once("=?") {
        out.push_str(before);
        let mut parts = word.splitn(3, '?');
        let (Some(_), Some(kind), Some(tail)) = (parts.next(), parts.next(), parts.next()) else {
            rest = word;
            continue;
        };
        let Some((data, after)) = tail.split_once("?=") else {
            rest = word;
            continue;
        };
        let bytes = if kind.eq_ignore_ascii_case("b") {
            base64(data)
        } else {
            quoted_printable(&data.replace('_', " "))
        };
        out.push_str(&String::from_utf8_lossy(&bytes));
        rest = after;
    }
    out.push_str(rest);
    out
}

/// Drops markup, styles and scripts: colours such as `#202124` look like codes.
fn strip_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, tag)) = rest.split_once('<') {
        out.push_str(before);
        let lower = tag.get(..6).unwrap_or(tag).to_ascii_lowercase();
        let close = if lower.starts_with("style") {
            "</style"
        } else if lower.starts_with("script") {
            "</script"
        } else {
            ""
        };
        let skip = tag.to_ascii_lowercase().find(close).unwrap_or(tag.len());
        rest = tag[skip..].split_once('>').map_or("", |(_, r)| r);
        out.push(' ');
    }
    out.push_str(rest);
    out.replace("&nbsp;", " ")
}

fn readable_text(raw: &str) -> String {
    let raw = raw.replace("\r\n", "\n");
    let mut out = String::new();
    let mut encoding = "";
    let mut block = String::new();
    let mut flush = |block: &mut String, encoding: &str| {
        let decoded = match encoding {
            "base64" => String::from_utf8_lossy(&base64(block)).into_owned(),
            "quoted-printable" => String::from_utf8_lossy(&quoted_printable(block)).into_owned(),
            _ => decode_words(block),
        };
        out.push_str(&strip_html(&decoded));
        out.push('\n');
        block.clear();
    };
    let mut body = false;
    for line in raw.lines() {
        let lower = line.to_ascii_lowercase();
        if line.starts_with("--") || lower.contains("body[text]") {
            flush(&mut block, if body { encoding } else { "" });
            // A multipart boundary starts new part headers; a single-part body starts at once.
            if line.starts_with("--") {
                encoding = "";
                body = false;
            } else {
                body = true;
            }
            continue;
        }
        if !body && let Some(value) = lower.strip_prefix("content-transfer-encoding:") {
            encoding = match value.trim() {
                "base64" => "base64",
                "quoted-printable" => "quoted-printable",
                _ => "",
            };
            continue;
        }
        if !body && lower.starts_with("content-") {
            continue;
        }
        if !body && line.is_empty() && !block.contains("Subject:") {
            body = true;
            continue;
        }
        block.push_str(line);
        block.push('\n');
    }
    flush(&mut block, if body { encoding } else { "" });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automations::otp::extract_otp;

    async fn serve(stream: tokio::io::DuplexStream, uids: &'static str, message: &'static str) {
        let mut io = BufReader::new(stream);
        io.write_all(b"* OK ready\r\n").await.unwrap();
        let mut line = String::new();
        while io.read_line(&mut line).await.unwrap() > 0 {
            let (tag, cmd) = line.trim().split_once(' ').unwrap();
            let reply = if cmd.starts_with("LOGIN") {
                assert_eq!(cmd, r#"LOGIN "a@example.invalid" "ab\"cd""#);
                String::new()
            } else if cmd.starts_with("UID SEARCH") {
                format!("* SEARCH {uids}\r\n")
            } else if cmd.starts_with("UID FETCH") {
                assert!(cmd.contains("BODY.PEEK[TEXT]"));
                let (head, body) = message.split_once("\r\n\r\n").unwrap();
                let head = format!("{head}\r\n\r\n");
                format!(
                    "* 2 FETCH (UID 9 BODY[HEADER.FIELDS (SUBJECT)] {{{}}}\r\n{head} BODY[TEXT]<0> {{{}}}\r\n{body})\r\n",
                    head.len(),
                    body.len()
                )
            } else {
                assert!(cmd == "EXAMINE INBOX" || cmd == "LOGOUT", "{cmd}");
                if cmd == "EXAMINE INBOX" {
                    "* 9 EXISTS\r\n* OK [UIDNEXT 10] Predicted next UID.\r\n".into()
                } else {
                    String::new()
                }
            };
            let out = format!("{reply}{tag} OK done\r\n");
            io.write_all(out.as_bytes()).await.unwrap();
            line.clear();
        }
    }

    async fn run(uids: &'static str, message: &'static str, after: Option<u32>) -> News {
        let (client, server) = tokio::io::duplex(1 << 16);
        let task = tokio::spawn(serve(server, uids, message));
        let mail = fetch(client, "a@example.invalid", "ab \"cd", after)
            .await
            .unwrap();
        task.await.unwrap();
        mail
    }

    #[tokio::test]
    async fn reads_code_from_encoded_bodies() {
        // "Ваш код подтверждения: 481516" as base64 HTML with a colour that looks like a code.
        let html = "Subject: =?UTF-8?B?0JLRhdC+0LQ=?=\r\n\r\n--b\r\nContent-Type: text/html; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\nPHN0eWxlPmF7Y29sb3I6IzIwMjEyNH08L3N0eWxlPjxwPtCS0LDRiCDQutC+0LQg0L/QvtC00YLQ\r\nstC10YDQttC00LXQvdC40Y86IDxiPjQ4MTUxNjwvYj48L3A+\r\n--b--\r\n";
        let mail = run("7 9", html, Some(8)).await;
        assert_eq!((mail.last, mail.texts.len()), (9, 1));
        assert!(!mail.texts[0].contains("202124"), "{}", mail.texts[0]);
        assert_eq!(extract_otp(&mail.texts[0]).as_deref(), Some("481516"));

        let qp = "Subject: Sign in\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n=D0=9A=D0=BE=D0=B4: 90=\r\n4412\r\n";
        let mail = run("9", qp, Some(8)).await;
        assert_eq!(extract_otp(&mail.texts[0]).as_deref(), Some("904412"));
    }

    #[tokio::test]
    async fn only_new_mail_is_read() {
        let text = "Subject: x\r\n\r\ncode 1234";
        // The first check remembers the position, even when nothing is unread.
        assert_eq!(
            run("7 9", text, None).await,
            News {
                last: 9,
                texts: vec![]
            }
        );
        assert_eq!(run("", text, None).await.last, 9);
        // An old message marked unread again is not a new one.
        assert!(run("7 9", text, Some(9)).await.texts.is_empty());
        // A code followed by a newsletter within one interval is still read.
        assert_eq!(run("8 9", text, Some(7)).await.texts.len(), 2);
    }

    #[test]
    fn credentials_cannot_inject_commands() {
        assert!(quote("a\r\nn2 DELETE INBOX").is_err());
        assert_eq!(quote(r#"a"b\"#).unwrap(), r#""a\"b\\""#);
    }
}
