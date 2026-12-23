use super::Message;
use crate::config::Options;
use reqwest::{Client, Url};
use serde_json::{Value, json};
use std::time::Duration;

const MAX_REPLY: usize = 4 * 1024 * 1024;

pub fn endpoint(raw: &str) -> Result<Url, String> {
    let mut url = Url::parse(raw.trim()).map_err(|_| crate::lang::t("Проверьте адрес сервера"))?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(crate::lang::t("Укажите HTTPS-адрес без параметров и данных входа").into());
    }
    let path = url.path().trim_end_matches('/');
    let path = if path.is_empty() {
        "/v1/chat/completions".into()
    } else if path.ends_with("/chat/completions") {
        path.into()
    } else {
        format!("{path}/chat/completions")
    };
    url.set_path(&path);
    Ok(url)
}

pub async fn complete(opts: &Options, messages: &[Message]) -> Result<String, String> {
    complete_with(opts, messages, async |client, request| {
        client
            .execute(request)
            .await
            .map_err(|_| crate::lang::t("Нет ответа от API. Проверьте адрес и подключение").into())
    })
    .await
}

async fn complete_with(
    opts: &Options,
    messages: &[Message],
    send: impl AsyncFnOnce(Client, reqwest::Request) -> Result<reqwest::Response, String>,
) -> Result<String, String> {
    if opts.key.trim().is_empty() || opts.model.trim().is_empty() {
        return Err(crate::lang::t("Укажите ключ и модель").into());
    }
    let url = endpoint(&opts.endpoint)?;
    let client = Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|_| crate::lang::t("Не удалось создать HTTPS-клиент"))?;
    let req = client
        .post(url)
        .bearer_auth(&opts.key)
        .json(&json!({"model":opts.model,"messages":messages,"stream":false}))
        .build()
        .map_err(|_| crate::lang::t("Проверьте API-ключ"))?;
    let response = send(client, req).await?;
    if !response.status().is_success() {
        return Err(crate::tr!(
            "Ошибка API · HTTP {}",
            response.status().as_u16()
        ));
    }
    let mut response = response;
    let mut body = Vec::new();
    while let Some(part) = response
        .chunk()
        .await
        .map_err(|_| crate::lang::t("Ответ API оборвался"))?
    {
        body.extend_from_slice(&part);
        if body.len() > MAX_REPLY {
            return Err(crate::lang::t("Ответ API слишком большой").into());
        }
    }
    let v: Value =
        serde_json::from_slice(&body).map_err(|_| crate::lang::t("Некорректный ответ API"))?;
    v["choices"][0]["message"]["content"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .ok_or_else(|| crate::lang::t("Ответ без текста").into())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn mock_completion() {
        let opts = Options {
            model: "demo".into(),
            endpoint: "https://mock.invalid".into(),
            key: "test".into(),
            ..Default::default()
        };
        let text = complete_with(
            &opts,
            &[Message {
                role: "user".into(),
                content: "Привет".into(),
            }],
            async |_, req| {
                assert_eq!(req.url().path(), "/v1/chat/completions");
                assert_eq!(req.headers()["authorization"], "Bearer test");
                let v: Value =
                    serde_json::from_slice(req.body().unwrap().as_bytes().unwrap()).unwrap();
                assert_eq!(v["messages"][0]["content"], "Привет");
                assert_eq!(v["model"], "demo");
                Ok(http::Response::new(r#"{"choices":[{"message":{"content":"Ответ"}}]}"#).into())
            },
        )
        .await
        .unwrap();
        assert_eq!(text, "Ответ");
        assert!(
            complete_with(
                &opts,
                &[],
                async |_, _| Ok(http::Response::new("{}").into())
            )
            .await
            .is_err()
        );
        assert!(endpoint("http://mock.invalid").is_err());
        assert!(endpoint("https://mock.invalid?key=value").is_err());
    }
}
