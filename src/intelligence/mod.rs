use serde::Deserialize;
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
    #[serde(default)]
    models: Vec<TagModel>,
}

#[derive(Deserialize)]
struct TagModel {
    name: String,
}

pub async fn probe_ollama(base_url: &str) -> OllamaStatus {
    let Ok(client) = reqwest::Client::builder()
        .no_proxy()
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
    let models = match client.get(&tags_url).send().await {
        Ok(r) if r.status().is_success() => r
            .json::<TagsResponse>()
            .await
            .map(|t| t.models.into_iter().map(|m| m.name).collect())
            .unwrap_or_default(),
        _ => Vec::new(),
    };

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
