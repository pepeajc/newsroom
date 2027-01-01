//! Second duplicate guard of the daily selection (ADR 037): the local model is asked whether a story about to be
//! approved tells the same event as one already approved. Two questions: find a candidate among the earlier items,
//! then confirm that pair on its own. Only a confirmed pair counts; any failure means "not a duplicate".

use crate::config::{Area, Config, ModelSpec};
use crate::db::Judged;
use crate::llm::Llm;
use crate::ollama::ChatRequest;
use anyhow::{Context, Result};
use jiff::{SignedDuration, Timestamp};
use serde_json::{Value, json};
use std::fmt::Write as _;
use std::path::Path;

const FIND_PROMPT: &str = "system_prompts/same_event_find.md";
const CONFIRM_PROMPT: &str = "system_prompts/same_event_confirm.md";
/// Items published further apart are never compared: by then it is a development, not the same report.
const WINDOW: SignedDuration = SignedDuration::from_hours(36);
const LISTED_SUMMARY_CHARS: usize = 150;
const SUMMARY_CHARS: usize = 300;
const MAX_TOKENS: u32 = 150;

pub struct SameEvent<'a> {
    llm: &'a Llm,
    model: &'a ModelSpec,
    find: String,
    confirm: String,
}

impl<'a> SameEvent<'a> {
    pub fn new(cfg: &'a Config, llm: &'a Llm) -> Result<Self> {
        let read = |p: &str| {
            let path = cfg.root.join(p);
            std::fs::read_to_string(&path)
                .with_context(|| format!("cannot read {}", path.display()))
        };
        Ok(Self {
            llm,
            model: &cfg.global.models.editor,
            find: read(FIND_PROMPT)?,
            confirm: read(CONFIRM_PROMPT)?,
        })
    }

    /// The item of `earlier` that reports the same event as `new`. A model failure is logged and counts as "none": a
    /// repeated story is a smaller loss than a missing one.
    pub async fn twin<'j>(&self, new: &Judged, earlier: &[&'j Judged]) -> Option<&'j Judged> {
        match self.try_twin(new, earlier).await {
            Ok(t) => t,
            Err(e) => {
                tracing::warn!("same-event check of '{}' failed: {e:#}", new.title.trim());
                None
            }
        }
    }

    async fn try_twin<'j>(
        &self,
        new: &Judged,
        earlier: &[&'j Judged],
    ) -> Result<Option<&'j Judged>> {
        let near: Vec<&'j Judged> = earlier
            .iter()
            .copied()
            .filter(|e| (e.when - new.when).abs() <= WINDOW)
            .collect();
        if near.is_empty() {
            return Ok(None);
        }
        let mut user = String::from("EARLIER:\n");
        for (n, e) in near.iter().enumerate() {
            writeln!(user, "{}. {}", n + 1, line(e, LISTED_SUMMARY_CHARS))?;
        }
        write!(user, "\nNEW:\n{}", line(new, SUMMARY_CHARS))?;
        let schema = json!({
            "type": "object",
            "properties": {
                "reason": {"type": "string", "maxLength": 80},
                "same_as": {"type": "integer", "minimum": 0, "maximum": near.len()},
            },
            "required": ["reason", "same_as"],
        });
        let found = self.ask(&self.find, &user, &schema).await?;
        let Some(twin) = found["same_as"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .and_then(|n| n.checked_sub(1))
            .and_then(|i| near.get(i).copied())
        else {
            return Ok(None);
        };
        let pair = format!(
            "A: {}\n\nB: {}",
            line(twin, SUMMARY_CHARS),
            line(new, SUMMARY_CHARS)
        );
        let schema = json!({
            "type": "object",
            "properties": {
                "event_a": {"type": "string", "maxLength": 90},
                "event_b": {"type": "string", "maxLength": 90},
                "same_event": {"type": "boolean"},
            },
            "required": ["event_a", "event_b", "same_event"],
        });
        let answer = self.ask(&self.confirm, &pair, &schema).await?;
        Ok((answer["same_event"] == Value::Bool(true)).then_some(twin))
    }

    async fn ask(&self, system: &str, user: &str, schema: &Value) -> Result<Value> {
        let req = ChatRequest {
            model: self.model,
            system: system.trim(),
            user,
            schema,
            temperature: 0.0,
            max_tokens: MAX_TOKENS,
        };
        Ok(self.llm.chat_json(&req).await?.json)
    }
}

fn line(j: &Judged, max: usize) -> String {
    let summary: String = j
        .summary
        .as_deref()
        .unwrap_or("")
        .chars()
        .take(max)
        .collect();
    let summary = summary.split_whitespace().collect::<Vec<_>>().join(" ");
    format!("{} — {summary}", j.title.trim())
}

/// One item of the battery (`tests/eval/<area>/same_event.toml`), in the order the selection saw them.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    id: i64,
    title: String,
    #[serde(default)]
    summary: String,
    published: Timestamp,
    /// Earlier items that report the same event.
    #[serde(default)]
    same_as: Vec<i64>,
    /// Earlier items where either answer is acceptable.
    #[serde(default)]
    either: Vec<i64>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Battery {
    items: Vec<Case>,
}

fn load_battery(path: &Path) -> Result<Vec<Case>> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    let b: Battery =
        toml::from_str(&text).with_context(|| format!("invalid {}", path.display()))?;
    for (i, c) in b.items.iter().enumerate() {
        for id in c.same_as.iter().chain(&c.either) {
            anyhow::ensure!(
                b.items[..i].iter().any(|e| e.id == *id),
                "item {}: {id} is not an earlier item",
                c.id
            );
        }
    }
    Ok(b.items)
}

/// Replays the battery like the selection does (a duplicate is not kept, so later items are not compared with it) and
/// prints missed and false duplicates. No database.
pub async fn eval_battery(cfg: &Config, area: &Area, llm: &Llm, path: &Path) -> Result<()> {
    let cases = load_battery(path)?;
    let check = SameEvent::new(cfg, llm)?;
    println!(
        "{}: {} items, model {}",
        area.id(),
        cases.len(),
        cfg.global.models.editor
    );
    let started = std::time::Instant::now();
    let mut kept: Vec<Judged> = Vec::new();
    let (mut expected, mut hit, mut missed, mut wrong, mut open) = (0, 0, 0, 0, 0);
    for c in &cases {
        let item = Judged {
            id: c.id,
            score: 0,
            title: c.title.clone(),
            summary: Some(c.summary.clone()),
            category: String::new(),
            when: c.published,
        };
        let is_dup = kept.iter().any(|k| c.same_as.contains(&k.id));
        expected += usize::from(is_dup);
        let earlier: Vec<&Judged> = kept.iter().collect();
        // Not `twin`: a battery must show model errors instead of counting them as "none".
        let twin = check.try_twin(&item, &earlier).await?.map(|t| t.id);
        let label = match twin {
            Some(t) if c.same_as.contains(&t) => {
                hit += 1;
                "ok   "
            }
            Some(t) if c.either.contains(&t) => {
                open += 1;
                "open "
            }
            Some(_) => {
                wrong += 1;
                "FALSE"
            }
            None if is_dup => {
                missed += 1;
                "MISS "
            }
            None => "     ",
        };
        println!(
            "  {label} {} {}{}",
            c.id,
            c.title.trim(),
            twin.map_or(String::new(), |t| format!(" = {t}"))
        );
        if twin.is_none() {
            kept.push(item);
        }
    }
    println!(
        "\nDuplicates {hit}/{expected} · missed {missed} · false {wrong} · open {open} · {:.0} s",
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::body_string_contains;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn item(id: i64, hours: i64, title: &str) -> Judged {
        Judged {
            id,
            score: 9,
            title: title.into(),
            summary: None,
            category: "x".into(),
            when: Timestamp::UNIX_EPOCH + SignedDuration::from_hours(hours),
        }
    }

    async fn answers(server: &MockServer, marker: &str, content: &str, times: u64) {
        Mock::given(body_string_contains(marker))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "message": {"role": "assistant", "content": content},
                "done": true, "done_reason": "stop",
            })))
            .expect(times)
            .mount(server)
            .await;
    }

    fn config(server: &MockServer) -> Config {
        let mut cfg = Config::load(Path::new(".")).unwrap();
        cfg.global.ollama.url = server.uri();
        cfg.global.models.editor = ModelSpec::Local("m".into());
        cfg
    }

    #[tokio::test]
    async fn only_a_confirmed_pair_is_a_duplicate() {
        for (same, expected) in [(true, Some(2)), (false, None)] {
            let server = MockServer::start().await;
            answers(&server, "EARLIER", r#"{"reason": "r", "same_as": 2}"#, 1).await;
            let confirm = format!(r#"{{"event_a": "a", "event_b": "b", "same_event": {same}}}"#);
            answers(&server, "A: Club sold", &confirm, 1).await;
            let cfg = config(&server);
            let llm = Llm::new(&cfg.global).unwrap();
            let check = SameEvent::new(&cfg, &llm).unwrap();
            let (a, b) = (item(1, 0, "Other"), item(2, 0, "Club sold"));
            let twin = check.twin(&item(3, 5, "Sale agreed"), &[&a, &b]).await;
            assert_eq!(twin.map(|t| t.id), expected);
        }
    }

    #[tokio::test]
    async fn no_candidate_old_items_and_failures_keep_the_story() {
        let server = MockServer::start().await;
        answers(
            &server,
            "NEW:\\nFresh",
            r#"{"reason": "r", "same_as": 0}"#,
            1,
        )
        .await;
        answers(&server, "NEW:\\nBroken", "not json", 1).await;
        let cfg = config(&server);
        let llm = Llm::new(&cfg.global).unwrap();
        let check = SameEvent::new(&cfg, &llm).unwrap();
        let old = item(1, 0, "Club sold");
        assert!(check.twin(&item(2, 1, "Fresh"), &[&old]).await.is_none());
        assert!(check.twin(&item(3, 1, "Broken"), &[&old]).await.is_none());
        // More than 36 h apart: the model is not asked (no mock would answer).
        assert!(check.twin(&item(4, 40, "Late"), &[&old]).await.is_none());
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
    }

    #[test]
    fn the_battery_is_well_formed() {
        let cases = load_battery(Path::new("tests/eval/nba/same_event.toml")).unwrap();
        assert!(cases.iter().filter(|c| !c.same_as.is_empty()).count() >= 10);
        assert!(cases.iter().filter(|c| c.same_as.is_empty()).count() >= 20);
    }
}
