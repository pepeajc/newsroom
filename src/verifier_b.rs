//! Verification B (PLAN §6, ADR 005, ADR 018): sentence-level verdicts from the verifier model.
//! Code splits the draft into numbered sentences; the model answers one verdict per sentence; code
//! flags everything that is not clearly `supported` (including sentences the model skipped).

use crate::config::{Area, Config};
use crate::facts::FactSheet;
use crate::llm::Llm;
use crate::ollama::ChatRequest;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::fs;

const PROMPT: &str = "system_prompts/verifier.md";
const ABBREVIATIONS: &[&str] = &[
    "jr", "sr", "dr", "mr", "vs", "st", "sra", "sres", "etc", "ee", "uu", "a.m", "p.m",
];

/// Splits a draft body (markdown) into checkable sentences: headings, bullets and table rows are
/// cleaned; table separators and empty lines are dropped.
pub fn split_sentences(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in body.lines() {
        let line = line.trim();
        if line.is_empty() || line.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ')) {
            continue;
        }
        // Sub-headings (`## …`) are labels that assert nothing; the `# ` headline is checked.
        if line.starts_with("##") {
            continue;
        }
        let line = line
            .trim_start_matches('#')
            .trim_start_matches(['-', '*'])
            .trim()
            .replace('|', " · ");
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        let line = line.trim_matches([' ', '·']).to_string();
        split_line(&line, &mut out);
    }
    out
}

fn split_line(line: &str, out: &mut Vec<String>) {
    let chars: Vec<char> = line.chars().collect();
    let mut start = 0;
    let mut i = 0;
    while i < chars.len() {
        if matches!(chars[i], '.' | '!' | '?' | '…') {
            let mut end = i + 1;
            while end < chars.len() && matches!(chars[end], '"' | '”' | '»' | '\'' | ')') {
                end += 1;
            }
            let boundary = end >= chars.len()
                || (chars[end].is_whitespace()
                    && chars[end..]
                        .iter()
                        .find(|c| !c.is_whitespace())
                        .is_none_or(|c| {
                            c.is_uppercase() || c.is_ascii_digit() || "\"“«¿¡".contains(*c)
                        }));
            if boundary && !(chars[i] == '.' && is_abbreviation(&chars[start..i])) {
                let s: String = chars[start..end].iter().collect();
                if s.chars().any(char::is_alphanumeric) {
                    out.push(s.trim().to_string());
                }
                start = end;
                i = end;
                continue;
            }
        }
        i += 1;
    }
    let rest: String = chars[start..].iter().collect();
    if rest.chars().any(char::is_alphanumeric) {
        out.push(rest.trim().to_string());
    }
}

/// `true` if the text before a `.` ends in an abbreviation or an initial (`Jr`, `T`, `J`).
fn is_abbreviation(before: &[char]) -> bool {
    let word: String = before
        .iter()
        .rev()
        .take_while(|c| c.is_alphabetic() || **c == '.')
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let w = word.to_lowercase();
    (word.chars().count() == 1 && word.chars().all(char::is_uppercase))
        || ABBREVIATIONS.contains(&w.as_str())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Supported,
    Unsupported,
    Contradicted,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SentenceResult {
    pub n: usize,
    pub sentence: String,
    pub verdict: Verdict,
    pub fact_ids: Vec<String>,
    pub reason: String,
    /// `true` if the sentence must be fixed: not `supported`, skipped by the model, or `supported`
    /// without naming a fact of the sheet.
    pub flagged: bool,
}

pub fn schema() -> Value {
    json!({
        "type": "object",
        "required": ["items"],
        "properties": {
            "items": {
                "type": "array",
                "items": {
                    "type": "object",
                    "required": ["n", "reason", "verdict", "fact_ids"],
                    "properties": {
                        "n": {"type": "integer"},
                        "reason": {"type": "string"},
                        "verdict": {"type": "string", "enum": ["supported", "unsupported", "contradicted"]},
                        "fact_ids": {"type": "array", "items": {"type": "string"}}
                    }
                }
            }
        }
    })
}

/// Fact sheet as the verifier reads it: one line per fact (team, scope and attribution included).
pub fn sheet_view(sheet: &FactSheet) -> String {
    let mut s = String::new();
    for f in &sheet.facts {
        s.push_str(&format!(
            "{} [{}, subject: {}, team: {}, scope: {}] {}",
            f.id,
            f.kind,
            f.subject,
            if f.team.is_empty() { "-" } else { &f.team },
            f.scope,
            f.text
        ));
        if let Some(a) = &f.attribution {
            s.push_str(&format!(" (attributed to: {a})"));
        }
        if let Some(d) = &f.date {
            s.push_str(&format!(" (dated: {d})"));
        }
        s.push('\n');
    }
    for q in &sheet.quotes {
        s.push_str(&format!(
            "{} [quote, speaker: {}] original: \"{}\" / translation: \"{}\"\n",
            q.id, q.speaker, q.original_text, q.translation
        ));
    }
    s
}

pub fn user_prompt(sheet: &FactSheet, sentences: &[String]) -> String {
    let numbered: String = sentences
        .iter()
        .enumerate()
        .map(|(i, s)| format!("{}. {s}\n", i + 1))
        .collect();
    format!(
        "FACT SHEET (event date: {}):\n{}\nSENTENCES:\n{}",
        sheet.event_date.as_deref().unwrap_or("unknown"),
        sheet_view(sheet),
        numbered
    )
}

#[derive(Deserialize)]
struct Raw {
    #[serde(default)]
    items: Vec<RawItem>,
}

#[derive(Deserialize)]
struct RawItem {
    n: i64,
    #[serde(default)]
    reason: String,
    verdict: Verdict,
    #[serde(default)]
    fact_ids: Vec<String>,
}

/// Merges the model's answer with the sentence list. Missing sentences are `unsupported`; unknown fact
/// ids are dropped; a `supported` verdict with no valid fact id is flagged.
pub fn build_results(
    answer: &Value,
    sentences: &[String],
    sheet: &FactSheet,
) -> Result<Vec<SentenceResult>> {
    let raw: Raw = serde_json::from_value(answer.clone())
        .context("the verifier answered with an unexpected JSON shape")?;
    let known: HashSet<&str> = sheet
        .facts
        .iter()
        .map(|f| f.id.as_str())
        .chain(sheet.quotes.iter().map(|q| q.id.as_str()))
        .collect();
    Ok(sentences
        .iter()
        .enumerate()
        .map(|(i, sentence)| {
            let n = i + 1;
            let item = raw
                .items
                .iter()
                .find(|it| usize::try_from(it.n).is_ok_and(|x| x == n));
            match item {
                None => SentenceResult {
                    n,
                    sentence: sentence.clone(),
                    verdict: Verdict::Unsupported,
                    fact_ids: vec![],
                    reason: "the verifier gave no verdict for this sentence".into(),
                    flagged: true,
                },
                Some(it) => {
                    let fact_ids: Vec<String> = it
                        .fact_ids
                        .iter()
                        .filter(|id| known.contains(id.as_str()))
                        .cloned()
                        .collect();
                    let flagged = it.verdict != Verdict::Supported || fact_ids.is_empty();
                    SentenceResult {
                        n,
                        sentence: sentence.clone(),
                        verdict: it.verdict,
                        fact_ids,
                        reason: it.reason.trim().to_string(),
                        flagged,
                    }
                }
            }
        })
        .collect())
}

/// Asks the verifier model for the verdicts of a draft body.
pub async fn verify_body(
    cfg: &Config,
    area: &Area,
    ollama: &Llm,
    body: &str,
    sheet: &FactSheet,
    model: &crate::config::ModelSpec,
) -> Result<Vec<SentenceResult>> {
    let sentences = split_sentences(body);
    if sentences.is_empty() {
        return Ok(vec![]);
    }
    let path = cfg.root.join(PROMPT);
    let system = fs::read_to_string(&path)
        .with_context(|| format!("cannot read {}", path.display()))?
        .replace("{{area_name}}", &area.settings.name);
    let max_tokens = u32::try_from(sentences.len() * 70 + 200)
        .unwrap_or(3500)
        .min(3500);
    let answer = ollama
        .chat_json(&ChatRequest {
            model,
            system: system.trim(),
            user: &user_prompt(sheet, &sentences),
            schema: &schema(),
            temperature: 0.0,
            max_tokens,
        })
        .await?;
    build_results(&answer.json, &sentences, sheet)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::facts::{Fact, Quote};

    fn sheet() -> FactSheet {
        let fact = |id: &str| Fact {
            id: id.into(),
            kind: "datum".into(),
            text: "t".into(),
            subject: "s".into(),
            team: "tm".into(),
            scope: "game".into(),
            origin: "S".into(),
            evidence: String::new(),
            attribution: None,
            source_url: String::new(),
            numbers_outside_evidence: vec![],
            entity: None,
            date: None,
        };
        FactSheet {
            factual_headline: String::new(),
            event_date: None,
            facts: vec![fact("f1"), fact("f2")],
            quotes: vec![Quote {
                id: "q1".into(),
                speaker: "x".into(),
                original_text: "a".into(),
                translation: "b".into(),
            }],
        }
    }

    #[test]
    fn splits_sentences_headings_bullets_and_tables() {
        let body = "# Título del partido\n\n## Reacciones\n\nCurry anotó 28.5 puntos. Kerr dijo: \"Jugamos bien.\" Luego T. J. McConnell y Jimmy Butler Jr. jugaron.\n\n- Primer punto\n\n| Jugador | Puntos |\n|---|---|\n| Curry | 28 |";
        assert_eq!(
            split_sentences(body),
            vec![
                "Título del partido",
                "Curry anotó 28.5 puntos.",
                "Kerr dijo: \"Jugamos bien.\"",
                "Luego T. J. McConnell y Jimmy Butler Jr. jugaron.",
                "Primer punto",
                "Jugador · Puntos",
                "Curry · 28",
            ]
        );
    }

    #[test]
    fn missing_and_unproven_sentences_are_flagged() {
        let sentences: Vec<String> = ["a", "b", "c", "d"].map(String::from).to_vec();
        let answer = json!({"items": [
            {"n": 1, "reason": "ok", "verdict": "supported", "fact_ids": ["f1", "zz"]},
            {"n": 2, "reason": "no fact", "verdict": "supported", "fact_ids": ["zz"]},
            {"n": 4, "reason": "wrong", "verdict": "contradicted", "fact_ids": ["f2"]}
        ]});
        let r = build_results(&answer, &sentences, &sheet()).unwrap();
        assert_eq!(
            r.iter().map(|x| x.flagged).collect::<Vec<_>>(),
            vec![false, true, true, true]
        );
        assert_eq!(r[0].fact_ids, vec!["f1"]);
        assert_eq!(r[2].verdict, Verdict::Unsupported);
        assert_eq!(r[3].verdict, Verdict::Contradicted);
    }

    #[test]
    fn quote_ids_count_as_known_facts() {
        let answer = json!({"items": [{"n": 1, "reason": "quote", "verdict": "supported", "fact_ids": ["q1"]}]});
        let r = build_results(&answer, &["a".to_string()], &sheet()).unwrap();
        assert!(!r[0].flagged);
    }

    #[test]
    fn prompt_numbers_sentences_and_shows_team_scope() {
        let p = user_prompt(&sheet(), &["Uno.".into(), "Dos.".into()]);
        assert!(p.contains("f1 [datum, subject: s, team: tm, scope: game] t"));
        assert!(p.contains("1. Uno.\n2. Dos."));
        assert!(p.contains("q1 [quote"));
    }
}
