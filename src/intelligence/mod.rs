use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OllamaStatus {
    pub available: bool,
    pub version: Option<String>,
    pub models: Vec<String>,
}

impl OllamaStatus {
    pub fn short_label(&self) -> String {
        if self.available {
            match &self.version {
                Some(v) if !v.is_empty() => format!("Ollama v{v}"),
                _ => "Ollama онлайн".to_string(),
            }
        } else {
            "Ollama офлайн".to_string()
        }
    }
}

#[derive(Deserialize)]
struct VersionResponse {
    version: String,
}

#[derive(Deserialize)]
struct TagsResponse {
    models: Vec<TagModel>,
}

#[derive(Deserialize)]
struct TagModel {
    name: String,
}

pub async fn probe_ollama(base_url: &str) -> OllamaStatus {
    let Ok(client) = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(2))
        .build()
    else {
        return OllamaStatus::default();
    };

    let version_url = format!("{}/api/version", base_url.trim_end_matches('/'));
    let Ok(resp) = client.get(&version_url).send().await else {
        return OllamaStatus::default();
    };
    if !resp.status().is_success() {
        return OllamaStatus::default();
    }
    let Ok(parsed) = resp.json::<VersionResponse>().await else {
        return OllamaStatus::default();
    };

    let tags_url = format!("{}/api/tags", base_url.trim_end_matches('/'));
    let Ok(response) = client
        .get(&tags_url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
    else {
        return OllamaStatus::default();
    };
    let Ok(tags) = response.json::<TagsResponse>().await else {
        return OllamaStatus::default();
    };
    let models = tags.models.into_iter().map(|m| m.name).collect();

    OllamaStatus {
        available: true,
        version: Some(parsed.version),
        models,
    }
}

pub fn spawn_ollama_poller<F>(
    handle: &tokio::runtime::Handle,
    refresh_notify: Arc<Notify>,
    on_status: F,
) where
    F: Fn(OllamaStatus) + Send + Sync + 'static,
{
    let callback = Arc::new(on_status);
    handle.spawn(async move {
        let base_url = "http://127.0.0.1:11434";
        loop {
            let status = probe_ollama(base_url).await;
            callback(status);

            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(10)) => {}
                _ = refresh_notify.notified() => {}
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_ollama_status_labels() {
        let off = OllamaStatus::default();
        assert_eq!(off.short_label(), "Ollama офлайн");

        let on = OllamaStatus {
            available: true,
            version: Some("0.6.2".to_string()),
            models: vec!["qwen2.5:7b".to_string()],
        };
        assert_eq!(on.short_label(), "Ollama v0.6.2");
    }
}

pub fn local(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    !name.is_empty() && !name.ends_with(":cloud") && !name.contains("-cloud")
}
pub const PULL_MODEL: &str = "qwen3:4b";
impl OllamaStatus {
    pub fn selected(&self) -> Option<&str> {
        self.models
            .iter()
            .filter(|m| local(m))
            .min_by_key(|m| !m.to_lowercase().starts_with("qwen"))
            .map(String::as_str)
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Message {
    pub role: String,
    pub content: String,
}
#[derive(Deserialize)]
struct Frame {
    error: Option<String>,
    message: Option<Message>,
    done: Option<bool>,
    status: Option<String>,
    completed: Option<u64>,
    total: Option<u64>,
}
#[derive(Default)]
struct Ndjson {
    bytes: Vec<u8>,
}
impl Ndjson {
    fn feed(&mut self, chunk: &[u8], mut receive: impl FnMut(Frame)) -> Result<(), String> {
        for part in chunk.split_inclusive(|b| *b == b'\n') {
            if self.bytes.len() + part.len() > 2_000_000 {
                return Err("Слишком большой фрагмент Ollama".into());
            }
            self.bytes.extend_from_slice(part);
            if !part.ends_with(b"\n") {
                continue;
            }
            if !self.bytes.iter().all(u8::is_ascii_whitespace) {
                let frame: Frame =
                    serde_json::from_slice(&self.bytes).map_err(|_| "Некорректный поток Ollama")?;
                if let Some(reason) = frame.error {
                    return Err(reason);
                }
                receive(frame);
            }
            self.bytes.clear();
        }
        Ok(())
    }
}
pub enum Request {
    Chat(String, Vec<Message>),
    Pull,
}
pub async fn stream(task: Request, publish: impl FnMut(String, Option<f32>)) -> Result<(), String> {
    stream_with(task, publish, async |url, body| {
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(3))
            .read_timeout(Duration::from_secs(120))
            .build()
            .map_err(|e| e.to_string())?;
        client
            .post(url)
            .json(&body)
            .send()
            .await
            .map_err(|e| format!("Ollama: {e}"))
    })
    .await
}

async fn stream_with(
    task: Request,
    mut publish: impl FnMut(String, Option<f32>),
    post: impl AsyncFnOnce(String, serde_json::Value) -> Result<reqwest::Response, String>,
) -> Result<(), String> {
    let pull = matches!(task, Request::Pull);
    let (route, body) = match task {
        Request::Chat(model, messages) => (
            "chat",
            serde_json::json!({"model":model,"messages":messages,"stream":true,"think":false}),
        ),
        Request::Pull => (
            "pull",
            serde_json::json!({"model":PULL_MODEL,"stream":true}),
        ),
    };
    let mut response = post(format!("http://127.0.0.1:11434/api/{route}"), body).await?;
    if !response.status().is_success() {
        let status = response.status();
        let reason = response
            .json::<serde_json::Value>()
            .await
            .ok()
            .and_then(|v| v["error"].as_str().map(str::to_owned));
        return Err(reason.unwrap_or_else(|| format!("Ollama: {status}")));
    }
    let mut parser = Ndjson::default();
    let mut done = false;
    loop {
        let chunk = response
            .chunk()
            .await
            .map_err(|e| format!("Поток прерван: {e}"))?;
        parser.feed(chunk.as_deref().unwrap_or(b"\n"), |frame| {
            if pull {
                let status = frame.status.unwrap_or_default();
                done = status == "success";
                match (frame.completed, frame.total) {
                    (Some(n), Some(total)) if total > 0 => {
                        let fraction = (n as f32 / total as f32).clamp(0., 1.);
                        publish(
                            format!("Загрузка Qwen · {:.1}%", fraction * 100.),
                            Some(fraction),
                        );
                    }
                    _ => publish(status, None),
                }
            } else {
                done = frame.done == Some(true);
                if let Some(m) = frame.message
                    && !m.content.is_empty()
                {
                    publish(m.content, None)
                }
            }
        })?;
        if done {
            return Ok(());
        }
        if chunk.is_none() {
            return Err("Ollama прервала ответ".into());
        }
    }
}

#[cfg(test)]
mod stream_tests {
    use super::*;
    #[test]
    fn local_qwen_first() {
        let mut s = OllamaStatus {
            models: vec!["llama".into(), "qwen:cloud".into(), "Qwen3:4b".into()],
            ..Default::default()
        };
        assert_eq!(s.selected(), Some("Qwen3:4b"));
        s.models.pop();
        assert_eq!(s.selected(), Some("llama"));
        s.models.clear();
        assert_eq!(s.selected(), None);
    }
    #[test]
    fn partial_utf8_and_multiple_frames() {
        let data =
            "{\"message\":{\"role\":\"assistant\",\"content\":\"Привет\"}}\r\n{\"done\":true}\n"
                .as_bytes();
        for size in [1, 3, data.len()] {
            let mut decoder = Ndjson::default();
            let mut received = String::new();
            let mut done = false;
            for chunk in data.chunks(size) {
                decoder
                    .feed(chunk, |f| {
                        if let Some(m) = f.message {
                            received += &m.content
                        }
                        done = f.done == Some(true)
                    })
                    .unwrap();
            }
            assert_eq!(received, "Привет");
            assert!(done);
        }
    }
    #[test]
    fn pull_and_error_frames() {
        let mut d = Ndjson::default();
        d.feed(b"{\"completed\":25,\"total\":100}\n", |f| {
            assert_eq!(f.completed, Some(25))
        })
        .unwrap();
        assert!(d.feed(b"{\"error\":\"failed\"}\n", |_| panic!()).is_err());
        assert!(Ndjson::default().feed(b"bad\n", |_| panic!()).is_err());
    }

    #[tokio::test]
    async fn mock_ollama_chat_and_pull() {
        let mut results = Vec::new();
        let request = Request::Chat(
            "qwen3:4b".into(),
            vec![Message {
                role: "user".into(),
                content: "Привет".into(),
            }],
        );
        stream_with(
            request,
            |v, p| results.push((v, p)),
            async |url, body| {
                assert_eq!(url, "http://127.0.0.1:11434/api/chat");
                assert_eq!(body["messages"][0]["content"], "Привет");
                assert_eq!(body["stream"], true);
                Ok(http::Response::new(
                    r#"{"message":{"role":"assistant","content":"Ответ"}}
{"done":true}"#,
                )
                .into())
            },
        )
        .await
        .unwrap();
        assert_eq!(results, [("Ответ".to_string(), None)]);
        results.clear();
        stream_with(
            Request::Pull,
            |v, p| results.push((v, p)),
            async |url, body| {
                assert_eq!(url, "http://127.0.0.1:11434/api/pull");
                assert_eq!(body["model"], PULL_MODEL);
                Ok(http::Response::new(
                    r#"{"status":"downloading","completed":3,"total":4}
{"status":"success"}"#,
                )
                .into())
            },
        )
        .await
        .unwrap();
        assert_eq!(
            results,
            [
                ("Загрузка Qwen · 75.0%".into(), Some(0.75)),
                ("success".into(), None)
            ]
        );
    }
}

pub mod byok;

pub async fn typewriter(text: &str, reduced: impl Fn() -> bool, mut emit: impl FnMut(String)) {
    let mut chars = text.chars();
    let step = (text.chars().count() / 240).clamp(1, 48);
    while !chars.as_str().is_empty() {
        if reduced() {
            emit(chars.as_str().to_owned());
            return;
        }
        emit(chars.by_ref().take(step).collect());
        if !chars.as_str().is_empty() {
            tokio::time::sleep(Duration::from_millis(18)).await
        }
    }
}

#[tokio::test]
async fn unicode_and_motion() {
    let mut pieces = vec![];
    typewriter("Я🔥!", || false, |s| pieces.push(s)).await;
    assert_eq!(pieces, ["Я", "🔥", "!"]);
    pieces.clear();
    typewriter("Я🔥!", || true, |s| pieces.push(s)).await;
    assert_eq!(pieces, ["Я🔥!"]);
}
