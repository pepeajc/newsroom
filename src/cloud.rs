//! OpenAI-compatible cloud client (Cloudflare Workers AI, ADR 020).
//!
//! Same contract as [`crate::ollama::Ollama`]: one non-streaming chat call, JSON constrained by a
//! schema, and timings. Differences that matter:
//! - Cloudflare takes `response_format: {type: "json_schema", json_schema: <schema>}` inline (no
//!   OpenAI-style `{name, schema, strict}` wrapper) and only on some models.
//! - There is no `num_ctx`/`keep_alive`; the model's own window applies.
//! - `usage.neurons` is the billed amount; it is recorded in [`Timings`] so a run can report cost.
//! - 429/5xx are retried; the API returns `{"success": false, "errors": [...]}` for failures.

use crate::config::CloudSettings;
use crate::ollama::{ChatRequest, ChatResponse, Timings};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const RETRIES: u32 = 2;
/// Upper bound for a single call: cloud generations are fast, but capacity queues exist.
const TIMEOUT_SECS: u64 = 300;

#[derive(Debug)]
pub struct Cloud {
    client: reqwest::Client,
    url: String,
    key: String,
    reasoning_effort: Option<String>,
}

impl Cloud {
    pub fn new(settings: &CloudSettings) -> Result<Self> {
        let account = required_env(&settings.account_id_env)?;
        let key = required_env(&settings.api_key_env)?;
        let base = settings.base_url.replace("{account_id}", &account);
        Ok(Self {
            client: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(5))
                .timeout(Duration::from_secs(TIMEOUT_SECS))
                .build()?,
            url: format!("{}/chat/completions", base.trim_end_matches('/')),
            key,
            reasoning_effort: settings.reasoning_effort.clone(),
        })
    }

    /// Structured call: the answer is parsed as JSON (validated by the provider when it can).
    pub async fn chat_json(&self, req: &ChatRequest<'_>) -> Result<ChatResponse> {
        let raw = self.chat(req, true).await?;
        let content = raw.content(req)?;
        let json = serde_json::from_str(&content).with_context(|| {
            format!(
                "{} returned invalid JSON: {}",
                req.model.model_id(),
                content
            )
        })?;
        Ok(ChatResponse {
            json,
            timings: raw.timings(),
        })
    }

    /// Free-text call (writers).
    pub async fn chat_text(&self, req: &ChatRequest<'_>) -> Result<(String, Timings)> {
        let raw = self.chat(req, false).await?;
        let content = raw.content(req)?;
        Ok((content, raw.timings()))
    }

    async fn chat(&self, req: &ChatRequest<'_>, structured: bool) -> Result<Raw> {
        let mut body = json!({
            "model": req.model.model_id(),
            "messages": [
                {"role": "system", "content": req.system},
                {"role": "user", "content": req.user},
            ],
            "temperature": req.temperature,
            "max_tokens": req.max_tokens,
            "stream": false,
        });
        if let Some(effort) = &self.reasoning_effort {
            body["reasoning_effort"] = json!(effort);
        }
        if structured && !req.schema.is_null() {
            body["response_format"] = json!({
                "type": "json_schema",
                "json_schema": req.schema,
            });
        }
        let started = Instant::now();
        let mut raw = self.post(&body).await?;
        if raw.finish_reason() == Some("length") {
            bail!(
                "{} hit max_tokens={} before finishing the answer",
                req.model.model_id(),
                req.max_tokens
            );
        }
        raw.elapsed = started.elapsed();
        Ok(raw)
    }

    async fn post(&self, body: &Value) -> Result<Raw> {
        let payload = serde_json::to_vec(body)?;
        let mut attempt = 0;
        loop {
            let result = self
                .client
                .post(&self.url)
                .bearer_auth(&self.key)
                .header("content-type", "application/json")
                .body(payload.clone())
                .send()
                .await;
            let retryable = match result {
                Ok(resp) if resp.status().is_success() => {
                    let bytes = resp.bytes().await?;
                    let raw: Raw = serde_json::from_slice(&bytes)
                        .context("unexpected response shape from the cloud provider")?;
                    if raw.choices.is_empty() {
                        bail!("cloud provider returned no choices: {}", raw.error_text());
                    }
                    return Ok(raw);
                }
                Ok(resp) => {
                    let status = resp.status();
                    let retry_after = resp
                        .headers()
                        .get("retry-after")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.parse::<u64>().ok());
                    let text = resp.text().await.unwrap_or_default();
                    let err = anyhow::anyhow!("cloud HTTP {status}: {}", summarise(&text));
                    if !(status.is_server_error() || status.as_u16() == 429) {
                        return Err(err);
                    }
                    if attempt >= RETRIES {
                        return Err(err);
                    }
                    attempt += 1;
                    let wait = retry_after.unwrap_or(500 * u64::from(attempt)).min(30);
                    tracing::warn!("{err:#}; retry {attempt}/{RETRIES} in {wait} ms");
                    tokio::time::sleep(Duration::from_millis(wait)).await;
                    continue;
                }
                Err(e) => anyhow::Error::new(e)
                    .context(format!("cannot reach the cloud provider at {}", self.url)),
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

fn required_env(name: &str) -> Result<String> {
    std::env::var(name).map_err(|_| {
        anyhow::anyhow!(
            "{name} is not set: put it in env.local (repo root) or export it. \
             See docs/notes/cloud.md"
        )
    })
}

/// Provider errors are JSON; keep the message, drop the noise.
fn summarise(text: &str) -> String {
    let trimmed = text.trim();
    if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
        if let Some(msg) = v["errors"][0]["message"].as_str() {
            return msg.to_string();
        }
        if let Some(msg) = v["error"]["message"].as_str() {
            return msg.to_string();
        }
    }
    trimmed.chars().take(300).collect()
}

#[derive(Deserialize)]
struct Raw {
    #[serde(default)]
    choices: Vec<Choice>,
    #[serde(default)]
    errors: Option<Value>,
    #[serde(default)]
    error: Option<Value>,
    #[serde(default)]
    usage: Option<Usage>,
    #[serde(skip)]
    elapsed: Duration,
}

#[derive(Deserialize)]
struct Choice {
    message: Message,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct Message {
    #[serde(default)]
    content: Option<String>,
}

#[derive(Deserialize)]
struct Usage {
    #[serde(default)]
    prompt_tokens: u64,
    #[serde(default)]
    completion_tokens: u64,
    #[serde(default)]
    neurons: Option<f64>,
}

impl Raw {
    fn finish_reason(&self) -> Option<&str> {
        self.choices
            .first()
            .and_then(|c| c.finish_reason.as_deref())
    }

    fn content(&self, req: &ChatRequest<'_>) -> Result<String> {
        self.choices
            .first()
            .and_then(|c| c.message.content.clone())
            .filter(|c| !c.trim().is_empty())
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "{} returned empty content (finish_reason={:?})",
                    req.model.model_id(),
                    self.finish_reason()
                )
            })
    }

    fn timings(&self) -> Timings {
        let usage = self.usage.as_ref();
        let secs = self.elapsed.as_secs_f64();
        Timings {
            total_duration: (secs * 1e9) as u64,
            prompt_eval_count: usage.map_or(0, |u| u.prompt_tokens),
            eval_count: usage.map_or(0, |u| u.completion_tokens),
            // End-to-end: cloud responses do not separate prefill from generation.
            eval_duration: (secs * 1e9) as u64,
            neurons: usage.and_then(|u| u.neurons),
        }
    }

    fn error_text(&self) -> String {
        self.errors
            .as_ref()
            .or(self.error.as_ref())
            .map(|v| v.to_string())
            .unwrap_or_else(|| "no details".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ModelSpec;
    use wiremock::matchers::{body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn settings(server: &MockServer) -> CloudSettings {
        // Point the placeholder account at the mock server: `{account_id}` must be substituted.
        unsafe { std::env::set_var("NEWSROOM_TEST_ACCOUNT", "acc") };
        unsafe { std::env::set_var("NEWSROOM_TEST_TOKEN", "tok") };
        CloudSettings {
            base_url: format!("{}/accounts/{{account_id}}/ai/v1", server.uri()),
            account_id_env: "NEWSROOM_TEST_ACCOUNT".into(),
            api_key_env: "NEWSROOM_TEST_TOKEN".into(),
            reasoning_effort: None,
        }
    }

    fn reply(content: &str, finish: &str) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(json!({
            "choices": [{"message": {"role": "assistant", "content": content}, "finish_reason": finish}],
            "usage": {"prompt_tokens": 100, "completion_tokens": 50, "neurons": 12.5},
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
    async fn sends_inline_json_schema_with_bearer_auth() {
        let server = MockServer::start().await;
        let schema = json!({"type": "object", "properties": {"ok": {"type": "boolean"}}});
        Mock::given(method("POST"))
            .and(path("/accounts/acc/ai/v1/chat/completions"))
            .and(header("authorization", "Bearer tok"))
            .and(body_partial_json(json!({
                "response_format": {"type": "json_schema", "json_schema": schema},
                "max_tokens": 100,
            })))
            .respond_with(reply(r#"{"ok":true}"#, "stop"))
            .expect(1)
            .mount(&server)
            .await;

        let cloud = Cloud::new(&settings(&server)).unwrap();
        let model = ModelSpec::cloud("@cf/test/model");
        let out = cloud.chat_json(&request(&model, &schema)).await.unwrap();
        assert_eq!(out.json, json!({"ok": true}));
        assert_eq!(out.timings.neurons, Some(12.5));
        assert_eq!(out.timings.eval_count, 50);
    }

    #[tokio::test]
    async fn text_mode_omits_response_format() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(reply("plain text", "stop"))
            .mount(&server)
            .await;
        let cloud = Cloud::new(&settings(&server)).unwrap();
        let model = ModelSpec::cloud("@cf/test/model");
        let (text, _) = cloud
            .chat_text(&request(&model, &Value::Null))
            .await
            .unwrap();
        assert_eq!(text, "plain text");
    }

    #[tokio::test]
    async fn truncated_answer_is_an_error() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(reply(r#"{"ok": tr"#, "length"))
            .mount(&server)
            .await;
        let cloud = Cloud::new(&settings(&server)).unwrap();
        let model = ModelSpec::cloud("@cf/test/model");
        let err = cloud
            .chat_json(&request(&model, &json!({})))
            .await
            .unwrap_err();
        assert!(format!("{err:#}").contains("max_tokens"), "{err:#}");
    }

    #[tokio::test]
    async fn provider_error_message_is_surfaced() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(400).set_body_json(json!({
                "success": false,
                "errors": [{"message": "Model has been deprecated"}],
            })))
            .expect(1)
            .mount(&server)
            .await;
        let cloud = Cloud::new(&settings(&server)).unwrap();
        let model = ModelSpec::cloud("@cf/test/model");
        let err = cloud
            .chat_json(&request(&model, &json!({})))
            .await
            .unwrap_err();
        assert!(
            format!("{err:#}").contains("Model has been deprecated"),
            "{err:#}"
        );
    }

    #[tokio::test]
    async fn missing_env_names_are_reported() {
        let server = MockServer::start().await;
        let mut s = settings(&server);
        s.api_key_env = "NEWSROOM_TEST_ABSENT".into();
        unsafe { std::env::remove_var("NEWSROOM_TEST_ABSENT") };
        let err = Cloud::new(&s).unwrap_err();
        assert!(
            format!("{err:#}").contains("NEWSROOM_TEST_ABSENT"),
            "{err:#}"
        );
    }
}
