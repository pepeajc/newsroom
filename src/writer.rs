//! Writer agents: prompt assembly (persona + skills + glossary + faithfulness rules + fact sheet).
//!
//! `write` runs the writers the editor chose for every story with a fact sheet (ADR 016).
//! See docs/PLAN.md §1 step 8 and §4.E.

use crate::config::{Area, Config, WriterProfile};
use crate::db::{Db, ToWrite};
use crate::facts::FactSheet;
use crate::llm::Llm;
use crate::ollama::ChatRequest;
use anyhow::{Context, Result, bail};
use std::fs;
use std::path::{Path, PathBuf};

pub const OUTPUT_DIR: &str = "output";

/// Mandatory rules appended to every writer prompt; cannot be disabled per profile.
pub const FAITHFULNESS_RULES: &str = "system_prompts/faithfulness_rules.md";

/// Placeholder shown by `write --show-prompt` until fact sheets exist.
pub const FACT_SHEET_PLACEHOLDER: &str = "(fact sheet JSON goes here)";

/// Builds the system prompt for `writer`. `fact_sheet` is the JSON fact sheet (Phase 6).
pub fn assemble_prompt(
    cfg: &Config,
    area: &Area,
    writer: &WriterProfile,
    fact_sheet: Option<&str>,
) -> Result<String> {
    let common = cfg.common_skills_dir();
    let mut out = String::new();

    out.push_str("# Persona\n\n");
    out.push_str(read(&area.resolve_asset(&writer.persona, &common))?.trim());
    out.push_str("\n\n");

    if !writer.skills.is_empty() {
        out.push_str("# Style skills\n\n");
        for rel in &writer.skills {
            out.push_str(read(&area.resolve_asset(rel, &common))?.trim());
            out.push_str("\n\n");
        }
    }

    if !area.glossary.terms.is_empty() {
        out.push_str("# Terminology\n\nWhen these terms appear, use the given translation:\n");
        for (src, dst) in &area.glossary.terms {
            out.push_str(&format!("- \"{src}\" → \"{dst}\"\n"));
        }
        out.push('\n');
    }

    let [min, max] = writer.word_range;
    out.push_str(&format!(
        "# Task\n\nWrite a news article in {} of {min}–{max} words, based only on the fact sheet below.\n\n",
        language_name(&area.settings.output_language)
    ));

    out.push_str(read(&cfg.root.join(FAITHFULNESS_RULES))?.trim());
    out.push_str("\n\n# FACT SHEET\n\n");
    out.push_str(fact_sheet.unwrap_or(FACT_SHEET_PLACEHOLDER));
    out.push('\n');
    Ok(out)
}

/// What the writer sees of the sheet: no evidence, URLs or checker flags (they cost context and the
/// writer must not copy source wording). K facts keep their date so the rules can require dating them.
pub fn writer_view(sheet: &FactSheet) -> String {
    let facts: Vec<serde_json::Value> = sheet
        .facts
        .iter()
        .map(|f| {
            let mut v = serde_json::json!({
                "id": f.id, "kind": f.kind, "origin": f.origin, "text": f.text,
                "subject": f.subject, "scope": f.scope,
            });
            if let Some(a) = &f.attribution {
                v["attribution"] = a.clone().into();
            }
            if let Some(d) = &f.date {
                v["date"] = d.clone().into();
            }
            v
        })
        .collect();
    serde_json::to_string_pretty(&serde_json::json!({
        "factual_headline": sheet.factual_headline,
        "event_date": sheet.event_date,
        "facts": facts,
        "quotes": sheet.quotes,
    }))
    .unwrap_or_default()
}

/// Splits the model's answer into headline (`# …` first line) and body.
pub fn split_draft(text: &str) -> (Option<String>, String) {
    let t = text.trim();
    match t.split_once('\n') {
        Some((first, rest)) if first.starts_with("# ") => (
            Some(first.trim_start_matches('#').trim().to_string()),
            rest.trim().to_string(),
        ),
        _ => (None, t.to_string()),
    }
}

/// Splits a stored draft file into its `---` front matter (without the fences) and the body.
pub fn split_front_matter(text: &str) -> (&str, &str) {
    text.strip_prefix("---\n")
        .and_then(|r| r.split_once("\n---\n"))
        .map(|(front, body)| (front, body.trim_start()))
        .unwrap_or(("", text))
}

pub fn word_count(s: &str) -> usize {
    s.split_whitespace().count()
}

fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars().flat_map(|c| c.to_lowercase()) {
        let c = match c {
            'á' | 'à' | 'ä' => 'a',
            'é' | 'è' | 'ë' => 'e',
            'í' | 'ï' => 'i',
            'ó' | 'ò' | 'ö' => 'o',
            'ú' | 'ü' => 'u',
            'ñ' => 'n',
            c => c,
        };
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_end_matches('-').chars().take(60).collect()
}

fn q(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// Markdown file with front matter (sources, writer, model, verification `pending`).
#[allow(clippy::too_many_arguments)]
fn render(
    area: &Area,
    job: &ToWrite,
    writer: &WriterProfile,
    sheet: &FactSheet,
    title: &str,
    body: &str,
    words: usize,
    now: &str,
    media_json: &str,
) -> String {
    // Parse media and format as YAML list
    let media_yaml = if let Ok(media) = serde_json::from_str::<Vec<serde_json::Value>>(media_json) {
        if media.is_empty() {
            String::new()
        } else {
            let mut yaml = String::from("media:\n");
            for item in media {
                if let (Some(kind), Some(url)) = (
                    item.get("kind").and_then(|v| v.as_str()),
                    item.get("url").and_then(|v| v.as_str()),
                ) {
                    yaml.push_str(&format!("  - kind: {}\n    url: {}\n", q(kind), q(url)));
                    if let Some(caption) = item.get("caption").and_then(|v| v.as_str()) {
                        yaml.push_str(&format!("    caption: {}\n", q(caption)));
                    }
                }
            }
            yaml
        }
    } else {
        String::new()
    };

    format!(
        "---\ntitle: {}\narea: {}\nlanguage: {}\nwriter: {}\nmodel: {}\nstatus: draft\nverification: pending\n\
         generated: {}\nevent_date: {}\nwords: {}\nsources:\n  - name: {}\n    url: {}\n{}---\n\n# {}\n\n{}\n",
        q(title),
        area.id(),
        area.settings.output_language,
        writer.id,
        q(writer.model.model_id()),
        now,
        sheet.event_date.as_deref().unwrap_or("null"),
        words,
        q(&job.source),
        q(&job.url),
        media_yaml,
        title,
        body
    )
}

const WRITE_NOW: &str =
    "Write the article now. First line: the headline as \"# Headline\". Then the body.";

/// A sheet this rich can carry a draft of the writer's minimum length (every draft that reached its range
/// had at least 6–8 facts, median 14–26; the short ones with 12–19 facts were the writer's, ADR 016 amendment).
/// Below it a short draft is the sheet's fault and faithfulness rule 6 forbids padding, so no retry.
const RETRY_MIN_FACTS: usize = 10;

/// One more try for a draft below its range when the sheet has enough facts to reach it.
fn retry_short(words: usize, min: u32, facts: usize) -> bool {
    (words as u32) < min && facts >= RETRY_MIN_FACTS
}

/// The retry replaces the first draft only if it is longer and not above the range.
fn keep_retry(first: usize, second: usize, max: u32) -> bool {
    second > first && (second as u32) <= max
}

/// The retry request: the short draft back, and what to do — more of the sheet's facts, nothing else.
fn short_hint(draft: &str, words: usize, min: u32, max: u32, facts: usize) -> String {
    format!(
        "Your draft below has {words} words; the article must have {min}–{max}. The fact sheet has {facts} facts \
         and the draft uses only part of them. Rewrite the article using more facts from the sheet, each told as \
         the sheet states it. Do not add anything that is not in the sheet, do not repeat facts and do not pad \
         with general remarks: if the sheet cannot fill the range, a shorter article is correct.\n\n\
         First line: the headline as \"# Headline\". Then the body.\n\n# YOUR DRAFT\n\n{}",
        draft.trim()
    )
}

/// Writes every pending (story, writer) pair of the area. Jobs are grouped by model so the backend does
/// not reload weights between drafts.
pub async fn run(
    cfg: &Config,
    area: &Area,
    db: &Db,
    ollama: &Llm,
    only_writer: Option<&str>,
    limit: Option<usize>,
) -> Result<()> {
    if let Some(w) = only_writer {
        area.writer(w)?;
    }
    let mut jobs: Vec<(&WriterProfile, ToWrite)> = Vec::new();
    for story in db.stories_to_write(area.id())? {
        for w in &story.writers {
            if only_writer.is_some_and(|o| o != w) {
                continue;
            }
            match area.writer(w) {
                Ok(profile) => {
                    if let Some(kind) = profile.requires_source {
                        let names = db.story_sources(story.story_id)?;
                        if !area
                            .source_kinds(names.iter().map(String::as_str))
                            .contains(&kind)
                        {
                            println!(
                                "  [skip] {} / {w} — the story has no {kind:?} item (requires_source)",
                                story.title.trim()
                            );
                            continue;
                        }
                    }
                    jobs.push((profile, story.clone()))
                }
                Err(e) => println!("  [skip] {} — {e:#}", story.title.trim()),
            }
        }
    }
    jobs.truncate(limit.unwrap_or(usize::MAX));
    jobs.sort_by(|a, b| a.0.model.model_id().cmp(b.0.model.model_id()));
    println!("Write: {} drafts to generate.", jobs.len());
    let now = jiff::ZonedDateTime::now();
    let dir = PathBuf::from(OUTPUT_DIR)
        .join(area.id())
        .join(now.date().to_string());
    for (writer, job) in jobs {
        match one(
            cfg,
            area,
            db,
            ollama,
            writer,
            &job,
            &dir,
            &now.timestamp().to_string(),
        )
        .await
        {
            Ok(()) => {}
            Err(e) => {
                db.set_error(job.article_id, &format!("{e:#}"))?;
                println!(
                    "  [ERR] {} / {} — {e:#} (retried next run)",
                    job.title.trim(),
                    writer.id
                );
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn one(
    cfg: &Config,
    area: &Area,
    db: &Db,
    ollama: &Llm,
    writer: &WriterProfile,
    job: &ToWrite,
    dir: &Path,
    now: &str,
) -> Result<()> {
    let sheet: FactSheet =
        serde_json::from_str(&job.sheet).context("stored fact sheet is invalid")?;
    let system = assemble_prompt(cfg, area, writer, Some(&writer_view(&sheet)))?;
    let max_tokens = (writer.word_range[1] * 2 + 300).min(3000);
    let ask = |user: String| {
        let system = &system;
        async move {
            ollama
                .chat_text(&ChatRequest {
                    model: &writer.model,
                    system,
                    user: &user,
                    schema: &serde_json::Value::Null,
                    temperature: writer.temperature,
                    max_tokens,
                })
                .await
        }
    };
    let (text, mut timings) = ask(WRITE_NOW.to_string()).await?;
    let (mut title, mut body) = split_draft(&text);
    if body.is_empty() {
        bail!("{} returned an empty draft", writer.model);
    }
    let [min, max] = writer.word_range;
    let first = word_count(&body);
    if retry_short(first, min, sheet.facts.len()) {
        let (again, t2) = ask(short_hint(&text, first, min, max, sheet.facts.len())).await?;
        timings.total_duration += t2.total_duration;
        let (t, b) = split_draft(&again);
        let second = word_count(&b);
        let kept = keep_retry(first, second, max);
        println!(
            "  [short] {} / {} — {first} words with {} facts, retried: {second} words ({})",
            job.title.trim(),
            writer.id,
            sheet.facts.len(),
            if kept { "kept" } else { "first draft kept" }
        );
        if kept {
            (title, body) = (t, b);
        }
    }
    let title = title.unwrap_or_else(|| sheet.factual_headline.clone());
    let words = word_count(&body);
    let path = dir.join(format!(
        "{}-{}--{}.md",
        job.story_id,
        slug(&title),
        writer.id
    ));
    fs::create_dir_all(dir)?;

    // Retrieve multimedia for this article
    let media_json = db
        .article_media(job.article_id)
        .unwrap_or_else(|_| "[]".to_string());

    fs::write(
        &path,
        render(
            area,
            job,
            writer,
            &sheet,
            &title,
            &body,
            words,
            now,
            &media_json,
        ),
    )?;
    db.save_draft(
        job.article_id,
        job.story_id,
        &writer.id,
        writer.model.model_id(),
        &path.to_string_lossy(),
        timings.seconds(),
    )?;
    let range = if (words as u32) < min {
        " (BELOW range)"
    } else if (words as u32) > max {
        " (ABOVE range)"
    } else {
        ""
    };
    println!(
        "  [ok] {} / {} — {words} words{range}, {:.0}s → {}",
        job.title.trim(),
        writer.id,
        timings.seconds(),
        path.display()
    );
    Ok(())
}

/// Rewrites a draft that failed verification: same persona, skills and fact sheet, plus the draft and the
/// concrete problems found (PLAN §6 "Correction"). Returns headline and body.
#[allow(clippy::too_many_arguments)]
pub async fn rewrite(
    cfg: &Config,
    area: &Area,
    ollama: &Llm,
    writer: &WriterProfile,
    sheet: &FactSheet,
    title: &str,
    body: &str,
    problems: &[String],
) -> Result<(String, String)> {
    let system = assemble_prompt(cfg, area, writer, Some(&writer_view(sheet)))?;
    let list: String = problems.iter().map(|p| format!("- {p}\n")).collect();
    let user = format!(
        "A fact-checker found problems in your previous draft.\n\nPREVIOUS DRAFT:\n# {title}\n\n{body}\n\n\
         PROBLEMS:\n{list}\nRewrite the article fixing every problem: delete or correct each flagged claim so that \
         it says only what the fact sheet says, keep what was correct, add nothing new. First line: the headline as \
         \"# Headline\". Then the body."
    );
    let (text, _) = ollama
        .chat_text(&ChatRequest {
            model: &writer.model,
            system: &system,
            user: &user,
            schema: &serde_json::Value::Null,
            temperature: writer.temperature.min(0.3),
            max_tokens: (writer.word_range[1] * 2 + 300).min(3000),
        })
        .await?;
    let (new_title, new_body) = split_draft(&text);
    if new_body.is_empty() {
        bail!("{} returned an empty rewrite", writer.model);
    }
    Ok((new_title.unwrap_or_else(|| title.to_string()), new_body))
}

/// Rebuilds a draft file keeping its front matter, with a new headline/body and verification status.
pub fn patch_draft(text: &str, title: &str, body: &str, verification: &str) -> String {
    let (front, _) = split_front_matter(text);
    let words = word_count(body);
    let front: Vec<String> = front
        .lines()
        .map(|l| {
            if l.starts_with("verification:") {
                format!("verification: {verification}")
            } else if l.starts_with("words:") {
                format!("words: {words}")
            } else if l.starts_with("title:") {
                format!("title: {}", q(title))
            } else {
                l.to_string()
            }
        })
        .collect();
    format!("---\n{}\n---\n\n# {title}\n\n{body}\n", front.join("\n"))
}

/// Human-readable language name for prompts (models follow names better than codes).
pub fn language_name(code: &str) -> &str {
    match code {
        "es" => "Spanish",
        "en" => "English",
        "fr" => "French",
        "it" => "Italian",
        "pt" => "Portuguese",
        "de" => "German",
        other => other,
    }
}

fn read(path: &Path) -> Result<String> {
    fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_draft_is_retried_only_with_a_rich_sheet_and_kept_only_if_better() {
        // 362: recap 110 words (range 120–500) with 18 facts → retried; 327: 84 words with 5 facts → not.
        assert!(retry_short(110, 120, 18));
        assert!(!retry_short(84, 120, 5));
        assert!(
            !retry_short(120, 120, 18),
            "the minimum is inside the range"
        );
        assert!(keep_retry(110, 180, 500));
        assert!(!keep_retry(110, 100, 500), "a shorter retry is dropped");
        assert!(
            !keep_retry(110, 520, 500),
            "a retry above the range is dropped"
        );
        let hint = short_hint("# T\n\nuno dos", 110, 120, 500, 18);
        assert!(
            hint.contains("110 words") && hint.contains("120–500") && hint.contains("18 facts")
        );
        assert!(hint.contains("do not pad") && hint.ends_with("# T\n\nuno dos"));
    }
    use std::path::PathBuf;

    #[test]
    fn headline_is_split_from_the_body() {
        let (t, b) = split_draft("# Gran noche\n\nTexto.");
        assert_eq!(t.as_deref(), Some("Gran noche"));
        assert_eq!(b, "Texto.");
        assert_eq!(split_draft("Sin título").0, None);
        assert_eq!(
            slug("¡Gran noche en Nueva York!"),
            "gran-noche-en-nueva-york"
        );
    }

    #[test]
    fn writer_view_hides_evidence_and_urls() {
        use crate::facts::Fact;
        let sheet = FactSheet {
            factual_headline: "H".into(),
            event_date: None,
            facts: vec![Fact {
                id: "k1".into(),
                kind: "datum".into(),
                text: "t".into(),
                subject: "s".into(),
                team: String::new(),
                scope: "career".into(),
                origin: "K".into(),
                evidence: "SECRET-EVIDENCE".into(),
                attribution: None,
                source_url: "http://x".into(),
                numbers_outside_evidence: vec![],
                entity: Some("e".into()),
                date: Some("2024".into()),
            }],
            quotes: vec![],
        };
        let v = writer_view(&sheet);
        assert!(v.contains("\"date\": \"2024\"") && !v.contains("SECRET") && !v.contains("http"));
    }

    #[test]
    fn prompt_contains_all_parts_in_order() {
        let cfg = Config::load(&PathBuf::from(env!("CARGO_MANIFEST_DIR"))).unwrap();
        let area = cfg.area("nba").unwrap();
        let writer = area.writer("recap").unwrap();
        let p = assemble_prompt(&cfg, area, writer, Some("{\"facts\":[]}")).unwrap();

        let order = [
            "# Persona",
            "Skill: Game recap structure",
            "Skill: Absolute dates",
            "\"rebound\" → \"rebote\"",
            "in Spanish of 120–500 words",
            "Faithfulness rules",
            "Headline: it must say what the fact sheet's `factual_headline` says",
            "# FACT SHEET",
            "{\"facts\":[]}",
        ];
        let mut pos = 0;
        for needle in order {
            let found = p[pos..]
                .find(needle)
                .unwrap_or_else(|| panic!("'{needle}' missing or out of order"));
            pos += found + needle.len();
        }
    }

    #[test]
    fn patch_draft_keeps_front_matter_and_updates_status() {
        let text = "---\ntitle: \"Old\"\nwriter: recap\nverification: pending\nwords: 3\n---\n\n# Old\n\nuno dos tres\n";
        let out = patch_draft(text, "New", "uno dos", "verified");
        assert!(out.contains("title: \"New\"") && out.contains("verification: verified"));
        assert!(out.contains("words: 2") && out.contains("writer: recap"));
        assert!(out.ends_with("# New\n\nuno dos\n"));
        let (front, body) = split_front_matter(&out);
        assert!(front.starts_with("title:") && body.starts_with("# New"));
    }
}
