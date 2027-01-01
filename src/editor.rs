//! Editor agent (pipeline steps 3–4, docs/PLAN.md §1, ADR 008): deterministic prefilter, then a
//! small model scores and routes one representative article per story, in batches, with a JSON
//! Schema. The model only proposes; category, writers and the rumour policy are re-checked here
//! against the area config, and the daily cap is applied deterministically.

use crate::config::{Area, Config, DISCARD, ModelSpec, RumourPolicy, SourceKind};
use crate::db::{Article, Db, ENTITY_WINDOW, Evaluation, Judged, state};
use crate::dedup::{self, Entities};
use crate::llm::Llm;
use crate::ollama::ChatRequest;
use crate::prefilter;
use crate::same_event::SameEvent;
use anyhow::{Context, Result};
use jiff::{SignedDuration, Timestamp, ZonedDateTime};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;

pub const EDITOR_PROMPT: &str = "system_prompts/editor.md";
const SUMMARY_CHARS: usize = 500;
const RUMOUR_LABELS: [&str; 3] = ["none", "attributed", "unattributed"];

/// The system prompt for an area plus its version tag (a hash: changes whenever the template or
/// the area's editorial config changes, so evaluations stay traceable).
pub struct EditorPrompt {
    pub system: String,
    pub version: String,
}

pub fn build_prompt(cfg: &Config, area: &Area) -> Result<EditorPrompt> {
    let path = cfg.root.join(EDITOR_PROMPT);
    let template = std::fs::read_to_string(&path)
        .with_context(|| format!("cannot read {}", path.display()))?;
    let s = &area.settings;
    let bullets = |v: &[String]| {
        if v.is_empty() {
            "- (none)".to_string()
        } else {
            v.iter()
                .map(|t| format!("- {t}"))
                .collect::<Vec<_>>()
                .join("\n")
        }
    };
    let routing = s
        .routing
        .iter()
        .map(|(cat, ws)| format!("- {cat}: {}", ws.join(", ")))
        .collect::<Vec<_>>()
        .join("\n");
    let categories = s
        .classification
        .categories
        .iter()
        .map(|c| match s.classification.descriptions.get(c) {
            Some(d) => format!("- {c}: {}", d.trim()),
            None => format!("- {c}"),
        })
        .collect::<Vec<_>>()
        .join("\n");
    let rumours = match s.selection.rumours {
        RumourPolicy::AttributedOnly => {
            "acceptable only when attributed to a named source or outlet; label them correctly."
        }
        RumourPolicy::Reject => {
            "we do not publish rumours or unconfirmed reports; label them correctly."
        }
        RumourPolicy::Allow => "acceptable; label them correctly.",
    };
    let system = template
        .replace("{{area_name}}", &s.name)
        .replace("{{output_language}}", &language_name(&s.output_language))
        .replace("{{categories}}", &categories)
        .replace("{{routing}}", &routing)
        .replace(
            "{{priority_topics}}",
            &bullets(&s.selection.priority_topics),
        )
        .replace("{{ignore_topics}}", &bullets(&s.selection.ignore_topics))
        .replace("{{rumours}}", rumours)
        .replace(
            "{{editor_instructions}}",
            s.selection.editor_instructions.trim(),
        );
    let version = format!("editor-{:016x}", fnv1a(system.as_bytes()));
    Ok(EditorPrompt { system, version })
}

fn language_name(code: &str) -> String {
    match code {
        "es" => "Spanish".into(),
        "en" => "English".into(),
        other => other.into(),
    }
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// JSON Schema for a batch: one entry per item id, categories and writers as enums.
pub fn batch_schema(area: &Area, ids: &[i64]) -> Value {
    let s = &area.settings;
    let mut writers: Vec<&String> = s.routing.values().flatten().collect();
    writers.sort();
    writers.dedup();
    json!({
        "type": "object",
        "required": ["items"],
        "properties": {"items": {
            "type": "array", "minItems": ids.len(), "maxItems": ids.len(),
            "items": {
                "type": "object",
                "required": ["id", "category", "relevance", "rumour", "writers", "reason"],
                "properties": {
                    "id": {"type": "integer", "enum": ids},
                    "category": {"type": "string", "enum": s.classification.categories},
                    "relevance": {"type": "integer", "minimum": 0, "maximum": 10},
                    "rumour": {"type": "string", "enum": RUMOUR_LABELS},
                    "writers": {"type": "array", "items": {"type": "string", "enum": writers}},
                    "reason": {"type": "string"}
                }
            }
        }}
    })
}

/// One story as the editor sees it: its representative article and the other outlets.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub article: Article,
    pub also_reported_by: Vec<String>,
}

/// Numbered item list for the user message (ids are article ids).
pub fn render_items(batch: &[Candidate]) -> String {
    let mut out = String::new();
    for c in batch {
        let a = &c.article;
        let _ = writeln!(out, "[{}] {}", a.id, a.title.trim());
        let _ = write!(
            out,
            "Source: {} ({}) · Published: {}",
            a.source,
            a.language,
            a.when.strftime("%Y-%m-%d %H:%M UTC")
        );
        if !c.also_reported_by.is_empty() {
            let _ = write!(
                out,
                " · Also reported by: {}",
                c.also_reported_by.join(", ")
            );
        }
        out.push('\n');
        if let Some(summary) = a
            .summary
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let short: String = summary.chars().take(SUMMARY_CHARS).collect();
            let _ = writeln!(out, "Summary: {short}");
        }
        out.push('\n');
    }
    out
}

/// A model answer for one item, after validation against the area config.
#[derive(Debug, Clone, PartialEq)]
pub struct Verdict {
    pub category: String,
    pub score: u8,
    pub rumour: String,
    pub writers: Vec<String>,
    pub reason: String,
    /// What validation had to fix (e.g. writers outside the routing).
    pub fixes: Vec<String>,
}

/// Parses a batch answer. Items the model skipped, duplicated or invented are absent from the map;
/// invalid entries map to an error.
pub fn parse_batch(area: &Area, ids: &[i64], answer: &Value) -> HashMap<i64, Result<Verdict>> {
    let mut out = HashMap::new();
    let Some(items) = answer.get("items").and_then(Value::as_array) else {
        return out;
    };
    for item in items {
        let Some(id) = item.get("id").and_then(Value::as_i64) else {
            continue;
        };
        if !ids.contains(&id) || out.contains_key(&id) {
            continue;
        }
        out.insert(id, validate(area, item));
    }
    out
}

fn validate(area: &Area, item: &Value) -> Result<Verdict> {
    let s = &area.settings;
    let text = |k: &str| {
        item.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string()
    };
    let category = text("category");
    anyhow::ensure!(
        s.classification.categories.contains(&category),
        "unknown category {category:?}"
    );
    let score = item
        .get("relevance")
        .and_then(Value::as_u64)
        .filter(|n| *n <= 10)
        .context("relevance missing or outside 0-10")?;
    let rumour = text("rumour");
    anyhow::ensure!(
        RUMOUR_LABELS.contains(&rumour.as_str()),
        "unknown rumour label {rumour:?}"
    );

    let allowed = s
        .routing
        .get(&category)
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut fixes = Vec::new();
    let mut writers: Vec<String> = Vec::new();
    for w in item
        .get("writers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(w) = w.as_str() else { continue };
        if !allowed.iter().any(|a| a == w) {
            fixes.push(format!("dropped writer {w:?} (not routed for {category})"));
        } else if !writers.iter().any(|x| x == w) {
            writers.push(w.to_string());
        }
    }
    if writers.is_empty()
        && let Some(first) = allowed.first()
    {
        fixes.push(format!("no valid writer; using {first:?}"));
        writers.push(first.clone());
    }
    Ok(Verdict {
        category,
        score: u8::try_from(score)?,
        rumour,
        writers,
        reason: text("reason"),
        fixes,
    })
}

/// Deterministic outcome of a verdict: `Err(reason)` → discarded, `Ok(())` → waits for a slot.
pub fn decide(area: &Area, v: &Verdict) -> std::result::Result<(), String> {
    let s = &area.settings;
    if v.category == DISCARD {
        return Err("editor: discard".into());
    }
    match (s.selection.rumours, v.rumour.as_str()) {
        (RumourPolicy::Reject, "attributed" | "unattributed") => {
            return Err("rumour (policy: reject)".into());
        }
        (RumourPolicy::AttributedOnly, "unattributed") => {
            return Err("unattributed rumour (policy: attributed_only)".into());
        }
        _ => {}
    }
    let threshold = s.general.threshold_for(&v.category);
    if v.score < threshold {
        return Err(format!("relevance {} < threshold {threshold}", v.score));
    }
    Ok(())
}

/// Applies `[general.always_pass]` (ADR 036) to an item of source kind `kind`: category, writers and "not a rumour" come
/// from config and the score is at least the category's threshold. The model's score, when there is one, only ranks.
pub fn always_pass(
    area: &Area,
    kind: Option<SourceKind>,
    verdict: Result<Verdict>,
) -> Result<Verdict> {
    let general = &area.settings.general;
    let Some(rule) = kind.and_then(|k| general.always_pass.get(&k)) else {
        return verdict;
    };
    let floor = general.threshold_for(&rule.category);
    let (score, reason, mut fixes) = match verdict {
        Ok(v) => (v.score, v.reason, v.fixes),
        Err(e) => (0, format!("no editor answer: {e:#}"), Vec::new()),
    };
    if score < floor {
        fixes.push(format!("always_pass: score {score} raised to {floor}"));
    }
    Ok(Verdict {
        category: rule.category.clone(),
        score: score.max(floor),
        rumour: "none".into(),
        writers: rule.writers.clone(),
        reason,
        fixes,
    })
}

/// Runs prefilter + editor + daily selection for one area. With `only`, just the articles from sources of that
/// kind are judged and just the stories holding one can be approved (first pass of `run`, ADR 034).
pub async fn run(
    cfg: &Config,
    area: &Area,
    db: &mut Db,
    ollama: &Llm,
    limit: Option<usize>,
    only: Option<SourceKind>,
) -> Result<()> {
    let general = &area.settings.general;
    let now = Timestamp::now();

    // (3) Prefilter.
    let mut kept = Vec::new();
    let mut dropped = 0;
    for a in db.new_articles(area.id())? {
        if only.is_some_and(|k| !area.source_kinds([a.source.as_str()]).contains(&k)) {
            continue;
        }
        match prefilter::check(
            &area.settings.prefilter,
            general.max_age_hours,
            now,
            &a.title,
            a.summary.as_deref(),
            a.when,
        ) {
            Some(why) => {
                db.set_state(a.id, state::PREFILTERED_OUT, Some(&why.to_string()))?;
                dropped += 1;
            }
            None => kept.push(a),
        }
    }
    println!("Prefilter: {} kept, {dropped} dropped.", kept.len());

    // One candidate per story not judged yet; the other new articles become `grouped`.
    let mut by_story: BTreeMap<i64, Vec<Article>> = BTreeMap::new();
    for a in kept {
        by_story.entry(a.story_id).or_default().push(a);
    }
    let mut candidates = Vec::new();
    for (story_id, mut arts) in by_story {
        if let Some(judged) = db.story_evaluation(story_id)? {
            for a in &arts {
                db.set_state(
                    a.id,
                    state::GROUPED,
                    Some(&format!("story judged via article {judged}")),
                )?;
            }
            continue;
        }
        // Representative: an article of an `always_pass` source (its rule goes by the representative's source), then
        // the longest summary (more context for the editor), then the oldest.
        arts.sort_by_key(|a| {
            (
                !area
                    .source_kinds([a.source.as_str()])
                    .iter()
                    .any(|k| general.always_pass.contains_key(k)),
                std::cmp::Reverse(a.summary.as_deref().map_or(0, str::len)),
                a.id,
            )
        });
        let rep = arts.remove(0);
        let mut also: Vec<String> = arts.iter().map(|a| a.source.clone()).collect();
        also.retain(|s| *s != rep.source);
        also.sort();
        also.dedup();
        for a in &arts {
            db.set_state(
                a.id,
                state::GROUPED,
                Some(&format!("story represented by article {}", rep.id)),
            )?;
        }
        candidates.push(Candidate {
            article: rep,
            also_reported_by: also,
        });
    }
    // Freshest stories first; --limit caps the number of stories sent to the model.
    candidates.sort_by_key(|c| std::cmp::Reverse(c.article.when));
    let total = candidates.len();
    candidates.truncate(limit.unwrap_or(usize::MAX));
    println!(
        "Editor: {} stories to evaluate ({total} pending).",
        candidates.len()
    );

    // (4) Editor, in batches.
    let prompt = build_prompt(cfg, area)?;
    let model = &cfg.global.models.editor;
    let (mut ok, mut failed) = (0, 0);
    for batch in candidates.chunks(general.editor_batch_size.max(1)) {
        let mut verdicts = ask(area, ollama, model, &prompt, batch).await;
        for c in batch {
            let id = c.article.id;
            // Anything the batch answer lacks is retried alone once.
            let verdict = match verdicts.remove(&id) {
                Some(Ok(v)) => Ok(v),
                _ => ask(area, ollama, model, &prompt, std::slice::from_ref(c))
                    .await
                    .remove(&id)
                    .unwrap_or_else(|| Err(anyhow::anyhow!("no answer for this item"))),
            };
            let kind = area
                .source_kinds([c.article.source.as_str()])
                .into_iter()
                .next();
            match always_pass(area, kind, verdict) {
                Ok(v) => {
                    let decision = decide(area, &v);
                    let ev = Evaluation {
                        model: model.model_id().to_string(),
                        score: v.score,
                        category: v.category.clone(),
                        writers: v.writers.clone(),
                        rumour: v.rumour.clone(),
                        reason: v.reason.clone(),
                        prompt_version: prompt.version.clone(),
                    };
                    let (st, why) = match &decision {
                        Ok(()) => (state::EVALUATED, None),
                        Err(why) => (state::DISCARDED, Some(why.as_str())),
                    };
                    db.save_evaluation(id, &ev, st, why)?;
                    ok += 1;
                    println!(
                        "  [{:>2}] {:<15} {:<20} {} — {}{}",
                        v.score,
                        v.category,
                        v.writers.join(","),
                        if decision.is_ok() { "PASS" } else { "drop" },
                        c.article.title.trim(),
                        if v.fixes.is_empty() {
                            String::new()
                        } else {
                            format!(" ({})", v.fixes.join("; "))
                        }
                    );
                }
                Err(e) => {
                    failed += 1;
                    println!(
                        "  [ERR] {} — {e:#} (stays new, retried next run)",
                        c.article.title.trim()
                    );
                }
            }
        }
    }
    println!("Evaluated {ok}, failed {failed}.");

    // Daily selection: best waiting stories up to the cap (local calendar day).
    let day_start = ZonedDateTime::now().start_of_day()?.timestamp();
    let quotas = &general.extra_daily_quota;
    let today = db.approved_after(area.id(), day_start)?;
    // Categories with their own quota (ADR 030) never use the general slots, and vice versa.
    let used = today
        .iter()
        .filter(|j| !quotas.contains_key(&j.category))
        .count();
    let slots = general.max_stories_per_day.saturating_sub(used);
    let not_before = now - SignedDuration::from_hours(i64::from(general.max_age_hours));
    let mut candidates = Vec::new();
    let mut unique = HashSet::new();
    for j in db.waiting_candidates(area.id(), not_before)? {
        let (story_id, writers) = db.story_and_writers(j.id)?;
        let sources = db.story_sources(story_id)?;
        let kinds = area.source_kinds(sources.iter().map(String::as_str));
        if only.is_some_and(|k| !kinds.contains(&k)) {
            continue;
        }
        // A story none of its writers may write must not take a slot from one that can be written.
        if !area.can_write(&writers, &kinds) {
            let why = "no writer can use it (requires_source)";
            db.set_state(j.id, state::DISCARDED, Some(why))?;
            println!("  UNUSABLE [{:>2}] {} — {why}", j.score, j.title.trim());
            continue;
        }
        if kinds.iter().any(|k| general.always_pass.contains_key(k)) {
            unique.insert(j.id);
        }
        candidates.push(j);
    }
    let (extra, waiting): (Vec<Judged>, Vec<Judged>) = candidates
        .into_iter()
        .partition(|j| quotas.contains_key(&j.category));
    println!(
        "\nSelection: {used}/{} approved today, {} waiting.",
        general.max_stories_per_day,
        waiting.len() + extra.len()
    );
    // Duplicate guard (ADR 029): needs the KB; without it every candidate is distinct.
    let tagger = if cfg.root.join("kb").join(area.id()).is_dir() {
        Some(crate::kb::Tagger::new(crate::kb::Kb::load(
            &cfg.root,
            area.id(),
        )?)?)
    } else {
        None
    };
    let entities = |j: &Judged| {
        tagger.as_ref().map_or_else(Entities::default, |t| {
            let text = format!("{}. {}", j.title, j.summary.as_deref().unwrap_or(""));
            let date = j.when.in_tz("UTC").map(|z| z.date());
            date.map_or_else(|_| Entities::default(), |d| t.entities(&text, d))
        })
    };
    let recent = db.approved_after(area.id(), now - SignedDuration::from_hours(48))?;
    // Scoreboard games are unique by themselves: no story is compared with the ones already approved either.
    for j in &recent {
        let (story_id, _) = db.story_and_writers(j.id)?;
        let sources = db.story_sources(story_id)?;
        let kinds = area.source_kinds(sources.iter().map(String::as_str));
        if kinds.iter().any(|k| general.always_pass.contains_key(k)) {
            unique.insert(j.id);
        }
    }
    let check = general
        .same_event_check
        .then(|| SameEvent::new(cfg, ollama))
        .transpose()?;
    let guard = Guard {
        entities: &entities,
        unique: &unique,
        same_event: check.as_ref(),
    };
    let (mut chosen, mut dups) = choose(waiting, &recent, slots, &guard).await;
    for (cat, cap) in quotas {
        let used = today.iter().filter(|j| &j.category == cat).count();
        let candidates: Vec<Judged> = extra
            .iter()
            .filter(|j| &j.category == cat)
            .cloned()
            .collect();
        println!(
            "  quota '{cat}': {used}/{cap} approved today, {} waiting.",
            candidates.len()
        );
        // Also against what this pass has just chosen: the same event may sit in two categories.
        let approved: Vec<Judged> = recent.iter().chain(&chosen).cloned().collect();
        let (c, d) = choose(candidates, &approved, cap.saturating_sub(used), &guard).await;
        chosen.extend(c);
        dups.extend(d);
    }
    for (j, of) in dups {
        db.set_state(
            j.id,
            state::DISCARDED,
            Some(&format!("duplicate event of approved '{}'", of.trim())),
        )?;
        println!(
            "  DUPLICATE [{:>2}] {} (same event as '{}')",
            j.score,
            j.title.trim(),
            of.trim()
        );
    }
    for j in chosen {
        db.approve(j.id)?;
        println!("  APPROVED [{:>2}] {}", j.score, j.title.trim());
    }
    Ok(())
}

/// What [`choose`] uses to recognise a repeated event.
pub struct Guard<'a> {
    pub entities: &'a dyn Fn(&Judged) -> Entities,
    /// Ids that are never duplicates, nor the original of one: one scoreboard item is one game, and a story about the
    /// same star's previous game is another event (ADR 036).
    pub unique: &'a HashSet<i64>,
    /// The model's check (ADR 037), asked only about a story the entity rule lets through.
    pub same_event: Option<&'a SameEvent<'a>>,
}

/// Daily selection (ADR 008 + ADR 029 + ADR 037): walks the waiting candidates best first and approves up to `slots`.
/// A candidate that is the same single-subject event as an already approved item (`approved`, or one chosen
/// earlier in this pass) of the same category within `ENTITY_WINDOW`, or that the model confirms as the same event as
/// one of them, is returned as a duplicate with the title of the item it repeats, and does not use a slot. Returns
/// `(to approve, duplicates)`.
pub async fn choose(
    waiting: Vec<Judged>,
    approved: &[Judged],
    slots: usize,
    guard: &Guard<'_>,
) -> (Vec<Judged>, Vec<(Judged, String)>) {
    let mut taken: Vec<(Judged, Entities)> = approved
        .iter()
        .map(|j| (j.clone(), (guard.entities)(j)))
        .collect();
    let (mut chosen, mut dups) = (Vec::new(), Vec::new());
    for cand in waiting {
        if chosen.len() >= slots {
            break;
        }
        let ents = (guard.entities)(&cand);
        let mut twin = None;
        if !guard.unique.contains(&cand.id) {
            twin = taken
                .iter()
                .find(|(t, te)| {
                    t.category == cand.category
                        && (t.when - cand.when).abs() <= ENTITY_WINDOW
                        && dedup::same_subject_event(te, &ents)
                })
                .map(|(t, _)| t.title.clone());
            if let (None, Some(check)) = (&twin, guard.same_event) {
                let earlier: Vec<&Judged> = taken
                    .iter()
                    .map(|(t, _)| t)
                    .filter(|t| !guard.unique.contains(&t.id))
                    .collect();
                twin = check.twin(&cand, &earlier).await.map(|t| t.title.clone());
            }
        }
        if let Some(title) = twin {
            dups.push((cand, title));
        } else {
            taken.push((cand.clone(), ents));
            chosen.push(cand);
        }
    }
    (chosen, dups)
}

/// One item of a labelled set (`tests/eval/<area>/editor.toml`).
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Labelled {
    pub title: String,
    #[serde(default)]
    pub summary: String,
    pub source: String,
    pub language: String,
    pub published: Timestamp,
    #[serde(default)]
    pub also_reported_by: Vec<String>,
    /// Acceptable categories.
    pub categories: Vec<String>,
    /// Expected outcome (passes threshold + policies); `None` = either.
    pub pass: Option<bool>,
    #[serde(default)]
    pub note: String,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct LabelledFile {
    items: Vec<Labelled>,
}

/// Runs the editor on a labelled set (no database) and prints category / outcome accuracy.
pub async fn eval_labelled(
    cfg: &Config,
    area: &Area,
    ollama: &Llm,
    path: &std::path::Path,
) -> Result<()> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    let file: LabelledFile =
        toml::from_str(&text).with_context(|| format!("invalid {}", path.display()))?;
    for (i, it) in file.items.iter().enumerate() {
        for c in &it.categories {
            anyhow::ensure!(
                area.settings.classification.categories.contains(c),
                "item {}: unknown category {c:?}",
                i + 1
            );
        }
    }
    let candidates: Vec<Candidate> = file
        .items
        .iter()
        .zip(1..)
        .map(|(it, id)| Candidate {
            article: Article {
                id,
                story_id: id,
                source: it.source.clone(),
                language: it.language.clone(),
                title: it.title.clone(),
                summary: Some(it.summary.clone()),
                when: it.published,
            },
            also_reported_by: it.also_reported_by.clone(),
        })
        .collect();
    let prompt = build_prompt(cfg, area)?;
    let model = &cfg.global.models.editor;
    println!(
        "{} items, model {model}, prompt {}",
        candidates.len(),
        prompt.version
    );
    let started = std::time::Instant::now();
    let (mut cat_ok, mut pass_ok, mut pass_total, mut errors) = (0, 0, 0, 0);
    for batch in candidates.chunks(area.settings.general.editor_batch_size.max(1)) {
        let mut verdicts = ask(area, ollama, model, &prompt, batch).await;
        for c in batch {
            let id = c.article.id;
            let label = &file.items[usize::try_from(id)? - 1];
            let v = match verdicts.remove(&id) {
                Some(Ok(v)) => v,
                other => {
                    errors += 1;
                    let e =
                        other.map_or("no answer".to_string(), |r| format!("{:#}", r.unwrap_err()));
                    println!("  ERR  {} — {e}", label.title);
                    continue;
                }
            };
            let passed = decide(area, &v).is_ok();
            let cat_good = label.categories.contains(&v.category);
            let pass_good = label.pass.is_none_or(|p| p == passed);
            cat_ok += usize::from(cat_good);
            if label.pass.is_some() {
                pass_total += 1;
                pass_ok += usize::from(pass_good);
            }
            println!(
                "  {}{} [{:>2}] {:<15} {:<10} {} — {}{}",
                if cat_good { ' ' } else { 'C' },
                if pass_good { ' ' } else { 'P' },
                v.score,
                v.category,
                v.rumour,
                if passed { "PASS" } else { "drop" },
                label.title,
                if cat_good && pass_good {
                    String::new()
                } else {
                    format!(
                        "\n         expected {:?} {}{}; model: {}",
                        label.categories,
                        label
                            .pass
                            .map_or("either", |p| if p { "PASS" } else { "drop" }),
                        if label.note.is_empty() {
                            String::new()
                        } else {
                            format!(" ({})", label.note)
                        },
                        v.reason
                    )
                }
            );
        }
    }
    println!(
        "\nCategory {cat_ok}/{n} · outcome {pass_ok}/{pass_total} · errors {errors} · {:.0} s",
        started.elapsed().as_secs_f64(),
        n = candidates.len()
    );
    Ok(())
}

/// One model call; transport or JSON failures yield an empty map (callers retry per item).
async fn ask(
    area: &Area,
    ollama: &Llm,
    model: &ModelSpec,
    prompt: &EditorPrompt,
    batch: &[Candidate],
) -> HashMap<i64, Result<Verdict>> {
    let ids: Vec<i64> = batch.iter().map(|c| c.article.id).collect();
    let schema = batch_schema(area, &ids);
    let user = render_items(batch);
    let req = ChatRequest {
        model,
        system: &prompt.system,
        user: &user,
        schema: &schema,
        temperature: 0.0,
        max_tokens: 200 + 150 * u32::try_from(batch.len()).unwrap_or(u32::MAX / 150),
    };
    match ollama.chat_json(&req).await {
        Ok(resp) => {
            tracing::info!(
                "editor batch of {}: {:.1}s, {} prompt tokens, {:.1} tok/s",
                batch.len(),
                resp.timings.seconds(),
                resp.timings.prompt_eval_count,
                resp.timings.tokens_per_second()
            );
            parse_batch(area, &ids, &resp.json)
        }
        Err(e) => {
            tracing::warn!("editor batch of {} failed: {e:#}", batch.len());
            HashMap::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn cfg() -> Config {
        Config::load(Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    #[test]
    fn prompt_is_filled_from_area_config() {
        let cfg = cfg();
        let area = cfg.area("nba").unwrap();
        let p = build_prompt(&cfg, area).unwrap();
        assert!(
            !p.system.contains("{{"),
            "unfilled placeholder:\n{}",
            p.system
        );
        assert!(p.system.contains("- trades: market"));
        assert!(
            p.system
                .contains("- records: On-court statistical milestones")
        );
        assert!(p.system.contains("Spanish-language NBA news desk"));
        assert!(p.version.starts_with("editor-"));
        assert_eq!(p.version, build_prompt(&cfg, area).unwrap().version);
    }

    #[test]
    fn writers_are_clamped_to_routing_and_bad_items_rejected() {
        let cfg = cfg();
        let area = cfg.area("nba").unwrap();
        let answer = json!({"items": [
            {"id": 1, "category": "games", "relevance": 8, "rumour": "none",
             "writers": ["recap", "market", "recap"], "reason": "r"},
            {"id": 2, "category": "trades", "relevance": 9, "rumour": "attributed",
             "writers": [], "reason": "r"},
            {"id": 3, "category": "weather", "relevance": 5, "rumour": "none", "writers": [], "reason": "r"},
            {"id": 4, "category": "games", "relevance": 5, "rumour": "none", "writers": [], "reason": "invented id"},
            {"id": 1, "category": "discard", "relevance": 0, "rumour": "none", "writers": [], "reason": "duplicate"}
        ]});
        let mut out = parse_batch(area, &[1, 2, 3, 5], &answer);
        let v1 = out.remove(&1).unwrap().unwrap();
        assert_eq!(v1.writers, ["recap"]);
        assert_eq!(v1.fixes.len(), 1);
        assert_eq!(out.remove(&2).unwrap().unwrap().writers, ["market"]);
        assert!(out.remove(&3).unwrap().is_err());
        assert!(
            out.is_empty(),
            "invented id 4 and missing id 5 must be absent"
        );
    }

    #[test]
    fn decisions_follow_threshold_and_rumour_policy() {
        let cfg = cfg();
        let area = cfg.area("nba").unwrap(); // threshold 7, attributed_only
        let v = |category: &str, score, rumour: &str| Verdict {
            category: category.into(),
            score,
            rumour: rumour.into(),
            writers: vec![],
            reason: String::new(),
            fixes: vec![],
        };
        assert!(decide(area, &v("games", 8, "none")).is_ok());
        assert!(decide(area, &v("trades", 9, "attributed")).is_ok());
        assert!(decide(area, &v("trades", 9, "unattributed")).is_err());
        assert!(decide(area, &v("games", 6, "none")).is_err());
        assert!(decide(area, &v(DISCARD, 10, "none")).is_err());
        // Previews have their own threshold (5 in the NBA area): a routine preview scored 6 passes.
        assert!(decide(area, &v("previews", 6, "none")).is_ok());
        assert!(decide(area, &v("previews", 4, "none")).is_err());
    }

    #[test]
    fn scoreboard_items_pass_whatever_the_editor_says() {
        let cfg = cfg();
        let area = cfg.area("nba").unwrap();
        let v = |score| Verdict {
            category: DISCARD.into(),
            score,
            rumour: "unattributed".into(),
            writers: vec![],
            reason: String::new(),
            fixes: vec![],
        };
        let results = Some(SourceKind::Results);
        let low = always_pass(area, results, Ok(v(4))).unwrap();
        assert_eq!((low.category.as_str(), low.score), ("games", 7));
        assert_eq!(low.writers, ["recap"]);
        assert!(decide(area, &low).is_ok());
        // A higher score is kept: it ranks the games inside the quota.
        assert_eq!(always_pass(area, results, Ok(v(9))).unwrap().score, 9);
        // No answer from the model does not hold the item back either.
        let none = always_pass(area, Some(SourceKind::Schedule), Err(anyhow::anyhow!("x")));
        let none = none.unwrap();
        assert_eq!((none.category.as_str(), none.score), ("previews", 5));
        assert!(decide(area, &none).is_ok());
        // Every other source keeps the editor's verdict.
        assert_eq!(
            always_pass(area, Some(SourceKind::Rss), Ok(v(4))).unwrap(),
            v(4)
        );
        assert!(always_pass(area, None, Err(anyhow::anyhow!("x"))).is_err());
    }

    #[test]
    fn items_render_with_ids_and_other_outlets() {
        let c = Candidate {
            article: Article {
                id: 42,
                story_id: 1,
                source: "ESPN".into(),
                language: "en".into(),
                title: " Kings fire Christie ".into(),
                summary: Some("x".repeat(900)),
                when: "2026-12-07T03:00:00Z".parse().unwrap(),
            },
            also_reported_by: vec!["Marca".into()],
        };
        let out = render_items(&[c]);
        assert!(out.starts_with("[42] Kings fire Christie\n"));
        assert!(out.contains("Published: 2026-12-07 03:00 UTC · Also reported by: Marca"));
        assert_eq!(out.matches('x').count(), SUMMARY_CHARS);
    }

    fn judged(id: i64, cat: &str, hours: i64, title: &str) -> Judged {
        Judged {
            id,
            score: 9,
            title: title.into(),
            summary: None,
            category: cat.into(),
            when: Timestamp::UNIX_EPOCH + SignedDuration::from_hours(hours),
        }
    }

    /// Entities by id: 1 = player, 10 = his team, 2 = another player.
    fn ents(j: &Judged) -> Entities {
        let (all, teams): (&[usize], &[usize]) = match j.id {
            1 | 2 | 5 => (&[1, 10], &[10]),
            3 => (&[2, 10], &[10]),
            _ => (&[], &[]),
        };
        Entities {
            all: all.iter().copied().collect(),
            teams: teams.iter().copied().collect(),
        }
    }

    /// The entity rule alone (no model).
    fn guard(unique: &HashSet<i64>) -> Guard<'_> {
        Guard {
            entities: &ents,
            unique,
            same_event: None,
        }
    }

    /// With the model check on: a repeated event frees its slot for the next story, and scoreboard games are left out
    /// of both sides of the comparison.
    #[tokio::test]
    async fn the_model_check_frees_the_slot_of_a_repeated_event() {
        use wiremock::matchers::body_string_contains;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        for (marker, content) in [
            ("NEW:\\nClub sale", r#"{"reason": "r", "same_as": 1}"#),
            ("NEW:\\nUnrelated", r#"{"reason": "r", "same_as": 0}"#),
            (
                "B: Club sale",
                r#"{"event_a": "a", "event_b": "b", "same_event": true}"#,
            ),
        ] {
            Mock::given(body_string_contains(marker))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "message": {"role": "assistant", "content": content},
                    "done": true, "done_reason": "stop",
                })))
                .expect(1)
                .mount(&server)
                .await;
        }
        let mut cfg = Config::load(std::path::Path::new(".")).unwrap();
        cfg.global.ollama.url = server.uri();
        cfg.global.models.editor = ModelSpec::Local("m".into());
        let llm = Llm::new(&cfg.global).unwrap();
        let check = SameEvent::new(&cfg, &llm).unwrap();
        let unique = HashSet::from([20, 21]);
        let guard = Guard {
            same_event: Some(&check),
            ..guard(&unique)
        };
        let approved = [
            judged(20, "games", 0, "Final score, game one"),
            judged(10, "trades", 0, "Club sold"),
        ];
        let waiting = vec![
            judged(11, "league_business", 2, "Club sale agreed"),
            judged(21, "games", 2, "Final score, game two"),
            judged(12, "trades", 2, "Unrelated"),
        ];
        let (chosen, dups) = choose(waiting, &approved, 2, &guard).await;
        let ids: Vec<i64> = chosen.iter().map(|j| j.id).collect();
        assert_eq!(ids, [21, 12]);
        assert_eq!((dups[0].0.id, dups[0].1.as_str()), (11, "Club sold"));
        for r in server.received_requests().await.unwrap() {
            assert!(!String::from_utf8_lossy(&r.body).contains("Final score"));
        }
    }

    #[tokio::test]
    async fn selection_skips_a_second_report_of_the_same_event() {
        let waiting = vec![
            judged(1, "injuries", 10, "Raptors lose Kawhi"),
            judged(2, "injuries", 12, "Kawhi injury: two more months"),
            judged(3, "injuries", 12, "Another Raptors player hurt"),
            judged(4, "trades", 12, "Unrelated"),
        ];
        let (chosen, dups) = choose(waiting, &[], 3, &guard(&HashSet::new())).await;
        let ids: Vec<i64> = chosen.iter().map(|j| j.id).collect();
        assert_eq!(ids, [1, 3, 4]);
        assert_eq!(dups.len(), 1);
        assert_eq!(
            (dups[0].0.id, dups[0].1.as_str()),
            (2, "Raptors lose Kawhi")
        );
    }

    #[tokio::test]
    async fn selection_compares_with_earlier_approvals_by_category_and_window() {
        let earlier = [judged(1, "injuries", 0, "Kawhi out")];
        // same category, 3 h apart: duplicate of an approval from a previous run.
        let (c, d) = choose(
            vec![judged(2, "injuries", 3, "Kawhi, again")],
            &earlier,
            5,
            &guard(&HashSet::new()),
        )
        .await;
        assert!(c.is_empty() && d.len() == 1);
        // other category, or more than 24 h apart: a different story.
        let (c, d) = choose(
            vec![judged(2, "trades", 3, "Kawhi trade")],
            &earlier,
            5,
            &guard(&HashSet::new()),
        )
        .await;
        assert_eq!((c.len(), d.len()), (1, 0));
        let (c, d) = choose(
            vec![judged(5, "injuries", 30, "Kawhi, next day")],
            &earlier,
            5,
            &guard(&HashSet::new()),
        )
        .await;
        assert_eq!((c.len(), d.len()), (1, 0));
        // a scoreboard item is its own game even if it looks like an approved story (ADR 036).
        let (c, d) = choose(
            vec![judged(2, "injuries", 3, "Kawhi, again")],
            &earlier,
            5,
            &guard(&HashSet::from([2])),
        )
        .await;
        assert_eq!((c.len(), d.len()), (1, 0));
        // duplicates do not use slots; no slots left approves nothing.
        let (c, _) = choose(
            vec![judged(4, "trades", 3, "x")],
            &earlier,
            0,
            &guard(&HashSet::new()),
        )
        .await;
        assert!(c.is_empty());
    }
}
