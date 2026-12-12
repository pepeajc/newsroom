//! Backend dispatch: one client object, local (Ollama) or cloud (OpenAI-compatible), chosen per
//! request by the [`ModelSpec`] carried in the [`ChatRequest`] (ADR 020).

use crate::cloud::Cloud;
use crate::config::{GlobalConfig, ModelSpec};
use crate::ollama::{ChatRequest, ChatResponse, Ollama, Timings};
use anyhow::{Result, bail};

pub struct Llm {
    local: Ollama,
    cloud: Option<CloudSlot>,
    /// False when every role in `[models]` is remote: a dead Ollama then only affects writers.
    needs_local: bool,
}

enum CloudSlot {
    Ready(Cloud),
    /// Cloud settings exist but the credentials could not be resolved; the error is deferred so
    /// commands that never touch a cloud model keep working.
    Unavailable(String),
}

impl Llm {
    pub fn new(global: &GlobalConfig) -> Result<Self> {
        let local = Ollama::new(&global.ollama)?;
        let cloud = global
            .cloud
            .as_ref()
            .map(|settings| match Cloud::new(settings) {
                Ok(c) => CloudSlot::Ready(c),
                Err(e) => CloudSlot::Unavailable(format!("{e:#}")),
            });
        let roles = [
            &global.models.editor,
            &global.models.facts,
            &global.models.verifier,
        ];
        let needs_local = roles.iter().any(|m| !m.is_cloud());
        Ok(Self {
            local,
            cloud,
            needs_local,
        })
    }

    /// True when the configured backends can serve a run: the local server answers, or the cloud is
    /// ready and no role in `[models]` is local. Writer models are per area and are not inspected, so a
    /// local writer with a dead Ollama fails at the `write` stage instead of skipping the whole run.
    pub async fn ping(&self) -> bool {
        if self.local.ping().await {
            return true;
        }
        !self.needs_local && matches!(self.cloud, Some(CloudSlot::Ready(_)))
    }

    pub async fn chat_json(&self, req: &ChatRequest<'_>) -> Result<ChatResponse> {
        match &req.model {
            ModelSpec::Local(_) => self.local.chat_json(req).await,
            ModelSpec::Cloud(_) => {
                let out = self.cloud(req.model)?.chat_json(req).await?;
                log_usage(req, &out.timings);
                Ok(out)
            }
        }
    }

    pub async fn chat_text(&self, req: &ChatRequest<'_>) -> Result<(String, Timings)> {
        match &req.model {
            ModelSpec::Local(_) => self.local.chat_text(req).await,
            ModelSpec::Cloud(_) => {
                let (text, timings) = self.cloud(req.model)?.chat_text(req).await?;
                log_usage(req, &timings);
                Ok((text, timings))
            }
        }
    }

    fn cloud(&self, spec: &ModelSpec) -> Result<&Cloud> {
        match &self.cloud {
            Some(CloudSlot::Ready(c)) => Ok(c),
            Some(CloudSlot::Unavailable(e)) => {
                bail!("model '{spec}' is remote but the cloud client is unavailable: {e}")
            }
            None => bail!(
                "model '{spec}' uses the cloud but config/global.toml has no [cloud] section (ADR 020)"
            ),
        }
    }
}

fn log_usage(req: &ChatRequest<'_>, timings: &Timings) {
    if let Some(neurons) = timings.neurons {
        tracing::info!(
            model = req.model.model_id(),
            neurons,
            completion_tokens = timings.eval_count,
            seconds = timings.seconds(),
            "cloud call"
        );
    }
}
