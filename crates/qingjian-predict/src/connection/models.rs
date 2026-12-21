//! 拉取 OpenAI 兼容接口的模型列表（`GET {base_url}/models`）：设置程序「云服务」页用。
//! 在独立线程里发请求，主线程等结果回来再刷新下拉列表；本机服务（Ollama 等）没填密钥也能拉。

use std::collections::HashSet;
use std::sync::mpsc;
use std::time::Duration;

use async_openai::error::OpenAIError;
use serde_json::Value;

use crate::chat::ApiFailure;
use crate::chat_client::{http_client, install_crypto_provider};
use crate::config::PredictConfig;
use crate::error::PredictError;
use crate::thinking_switch::host_of;

/// 拉取模型列表的下限超时（毫秒）：部分服务商的 `/models` 比单次聊天慢。
const MIN_TIMEOUT_MS: u64 = 8_000;

/// 一次进行中的模型列表拉取。
pub struct ModelListFetch {
    /// 后台线程送回的结果（去重排序后的模型 ID 列表）。
    result: mpsc::Receiver<Result<Vec<String>, PredictError>>,
}

impl ModelListFetch {
    /// 按配置发起模型列表请求。远程接口没填密钥时当场报错，本机地址（`localhost` / `127.0.0.1` / `::1`）允许不带密钥。
    pub fn start(config: &PredictConfig) -> Result<Self, PredictError> {
        let base_url = config.base_url.trim().trim_end_matches('/').to_owned();
        if base_url.is_empty() {
            return Err(PredictError::Api(OpenAIError::InvalidArgument(
                "base_url is empty".to_owned(),
            )));
        }
        let api_key = config.resolve_api_key();
        if api_key.is_none() && !is_local_host(&base_url) {
            return Err(PredictError::MissingApiKey(config.api_key_env.clone()));
        }
        let timeout = Duration::from_millis(config.timeout_ms.max(MIN_TIMEOUT_MS));
        let (sender, result) = mpsc::channel();
        std::thread::Builder::new()
            .name("qingjian-model-list".to_owned())
            .spawn(move || {
                let outcome = run(&base_url, api_key.as_deref(), timeout);
                match &outcome {
                    Ok(models) => tracing::info!(count = models.len(), "Fetched cloud model list"),
                    Err(error) => {
                        tracing::warn!(error = ?error, "Failed to fetch cloud model list")
                    }
                }
                let _ = sender.send(outcome);
            })?;
        Ok(Self { result })
    }

    /// 一直等到结果（在调用方的后台线程里等，等到了再去叫醒界面）。
    pub fn wait(self) -> Result<Vec<String>, PredictError> {
        self.result.recv().unwrap_or_else(|_| {
            Err(PredictError::Runtime(std::io::Error::other(
                "model list thread exited without a result",
            )))
        })
    }
}

fn run(
    base_url: &str,
    api_key: Option<&str>,
    timeout: Duration,
) -> Result<Vec<String>, PredictError> {
    install_crypto_provider();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let client = http_client(base_url);
    let url = format!("{base_url}/models");
    let timeout_ms = timeout.as_millis() as u64;
    runtime.block_on(async move {
        let mut request = client.get(&url);
        if let Some(key) = api_key {
            request = request.bearer_auth(key);
        }
        let response = tokio::time::timeout(timeout, request.send())
            .await
            .map_err(|_| PredictError::Timeout(timeout_ms))?
            .map_err(|error| PredictError::Api(OpenAIError::InvalidArgument(error.to_string())))?;
        let status = response.status();
        let body = tokio::time::timeout(timeout, response.text())
            .await
            .map_err(|_| PredictError::Timeout(timeout_ms))?
            .map_err(|error| PredictError::Api(OpenAIError::InvalidArgument(error.to_string())))?;
        if !status.is_success() {
            let failure = ApiFailure::from_http(status.as_u16(), &body);
            let detail = if failure.message.trim().is_empty() {
                format!("HTTP {}", status.as_u16())
            } else {
                format!("HTTP {}: {}", status.as_u16(), failure.message.trim())
            };
            return Err(PredictError::Api(OpenAIError::InvalidArgument(detail)));
        }
        let value: Value = serde_json::from_str(&body)?;
        let models = parse_model_ids(&value);
        if models.is_empty() {
            return Err(PredictError::EmptyReply);
        }
        Ok(models)
    })
}

/// 解析 `/models` 响应里的模型名：兼容 OpenAI `{"data":[{"id":...}]}`、`{"models":[...]}` 与裸数组。
fn parse_model_ids(body: &Value) -> Vec<String> {
    let entries = body
        .get("data")
        .and_then(Value::as_array)
        .or_else(|| body.get("models").and_then(Value::as_array))
        .or_else(|| body.as_array());
    let Some(entries) = entries else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut models = Vec::new();
    for entry in entries {
        let raw = entry
            .as_str()
            .or_else(|| entry.get("id").and_then(Value::as_str))
            .or_else(|| entry.get("name").and_then(Value::as_str));
        let Some(id) = raw.map(str::trim) else {
            continue;
        };
        let id = id.strip_prefix("models/").unwrap_or(id).trim();
        if !id.is_empty() && seen.insert(id.to_owned()) {
            models.push(id.to_owned());
        }
    }
    models.sort_by(|a, b| {
        a.to_ascii_lowercase()
            .cmp(&b.to_ascii_lowercase())
            .then_with(|| a.cmp(b))
    });
    models
}

fn is_local_host(base_url: &str) -> bool {
    matches!(
        host_of(base_url).as_deref(),
        Some("localhost" | "127.0.0.1" | "::1")
    )
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    use serde_json::json;

    use super::*;

    #[test]
    fn parses_openai_gemini_and_array_model_lists() {
        let openai = json!({
            "object": "list",
            "data": [
                { "id": "deepseek-chat" },
                { "id": "deepseek-flash" },
                { "id": "deepseek-chat" },
                { "id": "  " }
            ]
        });
        assert_eq!(
            parse_model_ids(&openai),
            ["deepseek-chat", "deepseek-flash"]
        );

        let gemini = json!({
            "models": [
                { "name": "models/gemini-2.5-flash" },
                { "id": "gemini-2.5-flash-lite" }
            ]
        });
        assert_eq!(
            parse_model_ids(&gemini),
            ["gemini-2.5-flash", "gemini-2.5-flash-lite"]
        );

        let bare = json!(["qwen2.5:7b", "llama3.2:3b"]);
        assert_eq!(parse_model_ids(&bare), ["llama3.2:3b", "qwen2.5:7b"]);
    }

    #[test]
    fn fetches_models_from_local_server_without_requiring_api_key() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut lines = BufReader::new(&stream).lines();
            let request_line = lines.next().unwrap().unwrap();
            for line in lines {
                if line.unwrap().is_empty() {
                    break;
                }
            }
            let body = r#"{"data":[{"id":"qwen2.5:7b"},{"id":"deepseek-flash"}]}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
            request_line
        });

        let config = PredictConfig {
            base_url: format!("http://{addr}/v1/"),
            api_key: None,
            api_key_env: "QINGJIAN_UNSET_TEST_KEY".to_owned(),
            ..PredictConfig::default()
        };
        let models = ModelListFetch::start(&config).unwrap().wait().unwrap();
        assert_eq!(models, ["deepseek-flash", "qwen2.5:7b"]);
        assert_eq!(server.join().unwrap(), "GET /v1/models HTTP/1.1");
    }

    #[test]
    fn remote_host_without_api_key_fails_immediately() {
        let config = PredictConfig {
            base_url: "https://api.deepseek.com".to_owned(),
            api_key: None,
            api_key_env: "QINGJIAN_UNSET_TEST_KEY".to_owned(),
            ..PredictConfig::default()
        };
        let err = ModelListFetch::start(&config).err().unwrap();
        assert!(matches!(err, PredictError::MissingApiKey(_)));
    }
}
