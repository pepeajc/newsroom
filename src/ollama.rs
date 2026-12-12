//! Minimal Ollama `/api/chat` client (docs/PLAN.md §5, ADR 008).
//! Every call is non-streaming, sets `num_ctx` explicitly (Ollama silently truncates otherwise),
//! and constrains the answer with a JSON Schema through `format`.

use crate::config::{ModelSpec, OllamaSettings};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;

/// Transport errors and 5xx answers are retried this many times (with a short backoff).
const RETRIES: u32 = 2;

pub struct Ollama {
    client: reqwest::Client,
    url: String,
    num_ctx: u32,
    keep_alive: String,
}

/// One structured chat request.
pub struct ChatRequest<'a> {
    pub model: &'a ModelSpec,
    pub system: &'a str,
    pub user: &'a str,
    pub schema: &'a Value,
    pub temperature: f32,
    pub max_tokens: u32,
}

/// Parsed answer plus Ollama's own timings.
#[derive(Debug)]
pub struct ChatResponse {
    pub json: Value,
    pub timings: Timings,
}

#[derive(Debug, Default, Deserialize, Clone, Copy)]
pub struct Timings {
    /// Nanoseconds.
    #[serde(default)]
    pub total_duration: u64,
    #[serde(default)]
    pub prompt_eval_count: u64,
    #[serde(default)]
    pub eval_count: u64,
    /// Nanoseconds.
    #[serde(default)]
    pub eval_duration: u64,
    /// Billed units reported by a cloud provider (Cloudflare neurons). Not part of Ollama's answer.
    #[serde(skip)]
    pub neurons: Option<f64>,
}

impl Timings {
    pub fn seconds(&self) -> f64 {
        self.total_duration as f64 / 1e9
    }
    pub fn tokens_per_second(&self) -> f64 {
        if self.eval_duration == 0 {
            0.0
        } else {
            self.eval_count as f64 / (self.eval_duration as f64 / 1e9)
        }
    }
}

#[derive(Deserialize)]
struct RawResponse {
    message: RawMessage,
    #[serde(default)]
    done_reason: Option<String>,
    #[serde(flatten)]
    timings: Timings,
}

#[derive(Deserialize)]
struct RawMessage {
    content: String,
}

impl Ollama {
    pub fn new(settings: &OllamaSettings) -> Result<Self> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            // Long generations on a 4 GB GPU can take minutes.
            .timeout(Duration::from_secs(1800))
            .build()?;
        Ok(Self {
            client,
            url: settings.url.trim_end_matches('/').to_string(),
            num_ctx: settings.num_ctx,
            keep_alive: settings.keep_alive.clone(),
        })
    }

    /// True when the server answers `/api/tags` (used by `run` to skip LLM stages early).
    pub async fn ping(&self) -> bool {
        match self
            .client
            .get(format!("{}/api/tags", self.url))
            .send()
            .await
        {
            Ok(r) => r.status().is_success(),
            Err(_) => false,
        }
    }

    /// Sends one chat request and parses the content as JSON. Thinking is disabled; models
    /// that reject the `think` flag are retried without it.
    pub async fn chat_json(&self, req: &ChatRequest<'_>) -> Result<ChatResponse> {
        let raw = self.chat(req, Some(req.schema)).await?;
        let json = serde_json::from_str(&raw.message.content).with_context(|| {
            format!(
                "{} returned invalid JSON: {}",
                req.model, raw.message.content
            )
        })?;
        Ok(ChatResponse {
            json,
            timings: raw.timings,
        })
    }

    /// Free-text answer (writers). `req.schema` is ignored.
    pub async fn chat_text(&self, req: &ChatRequest<'_>) -> Result<(String, Timings)> {
        let raw = self.chat(req, None).await?;
        Ok((raw.message.content, raw.timings))
    }

    async fn chat(&self, req: &ChatRequest<'_>, format: Option<&Value>) -> Result<RawResponse> {
        let mut body = json!({
            "model": req.model.model_id(),
            "stream": false,
            "think": false,
            "keep_alive": self.keep_alive,
            "options": {
                "temperature": req.temperature,
                "num_ctx": self.num_ctx,
                "num_predict": req.max_tokens,
            },
            "messages": [
                {"role": "system", "content": req.system},
                {"role": "user", "content": req.user},
            ],
        });
        if let Some(f) = format {
            body["format"] = f.clone();
        }
        let raw = match self.post(&body).await {
            Err(e) if format!("{e:#}").contains("think") => {
                body.as_object_mut().unwrap().remove("think");
                self.post(&body).await?
            }
            other => other?,
        };
        if raw.done_reason.as_deref() == Some("length") {
            bail!(
                "{} hit num_predict={} before finishing the answer",
                req.model,
                req.max_tokens
            );
        }
        Ok(raw)
    }

    async fn post(&self, body: &Value) -> Result<RawResponse> {
        let url = format!("{}/api/chat", self.url);
        let payload = serde_json::to_vec(body)?;
        let mut attempt = 0;
        loop {
            let result = self
                .client
                .post(&url)
                .header("content-type", "application/json")
                .body(payload.clone())
                .send()
                .await;
            let retryable = match result {
                Ok(resp) if resp.status().is_success() => {
                    let bytes = resp.bytes().await?;
                    return serde_json::from_slice(&bytes)
                        .context("unexpected response shape from Ollama /api/chat");
                }
                Ok(resp) => {
                    let status = resp.status();
                    let text = resp.text().await.unwrap_or_default();
                    let err = anyhow::anyhow!("Ollama HTTP {status}: {text}");
                    if !status.is_server_error() {
                        return Err(err);
                    }
                    err
                }
                Err(e) => anyhow::Error::new(e).context(format!("cannot reach Ollama at {url}")),
            };
            if attempt >= RETRIES {
                return Err(retryable);
            }
            attempt += 1;
            tracing::warn!("{retryable:#}; retry {attempt}/{RETRIES}");
            tokio::time::sleep(Duration::from_millis(500 * u64::from(attempt))).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{body_partial_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn client(server: &MockServer) -> Ollama {
        Ollama::new(&OllamaSettings {
            url: server.uri(),
            num_ctx: 4096,
            keep_alive: "1m".into(),
        })
        .unwrap()
    }

    fn reply(content: &str) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({
            "message": {"role": "assistant", "content": content},
            "done": true, "done_reason": "stop",
            "total_duration": 2_000_000_000u64, "prompt_eval_count": 100,
            "eval_count": 50, "eval_duration": 1_000_000_000u64,
        }))
    }

    fn request<'a>(model: &'a ModelSpec, schema: &'a Value) -> ChatRequest<'a> {
        ChatRequest {
            model,
            system: "s",
            user: "u",
            schema,
            temperature: 0.0,
            max_tokens: 100,
        }
    }

    #[tokio::test]
    async fn sends_schema_and_context_and_parses_json() {
        let server = MockServer::start().await;
        let schema = json!({"type": "object"});
        Mock::given(method("POST"))
            .and(path("/api/chat"))
            .and(body_partial_json(json!({
                "stream": false, "think": false, "format": {"type": "object"},
                "options": {"num_ctx": 4096, "num_predict": 100}
            })))
            .respond_with(reply(r#"{"ok": true}"#))
            .expect(1)
            .mount(&server)
            .await;
        let model = ModelSpec::Local("m".into());
        let out = client(&server)
            .chat_json(&request(&model, &schema))
            .await
            .unwrap();
        assert_eq!(out.json, json!({"ok": true}));
        assert_eq!(out.timings.seconds(), 2.0);
        assert_eq!(out.timings.tokens_per_second(), 50.0);
    }

    #[tokio::test]
    async fn retries_server_errors_then_fails_on_invalid_json() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(503))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .respond_with(reply("not json"))
            .mount(&server)
            .await;
        let schema = json!({});
        let model = ModelSpec::Local("m".into());
        let err = client(&server)
            .chat_json(&request(&model, &schema))
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("invalid JSON"), "{err:#}");
    }

    #[tokio::test]
    async fn client_errors_are_not_retried() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(404).set_body_string("model not found"))
            .expect(1)
            .mount(&server)
            .await;
        let schema = json!({});
        let model = ModelSpec::Local("m".into());
        let err = client(&server)
            .chat_json(&request(&model, &schema))
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("model not found"));
    }
}
