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
/// Pseudo-id of the sheet's `factual_headline` in the verifier prompt: a title supported only by the headline
/// has no fact to name, and a `supported` verdict without an id is flagged (ADR 018).
pub const TITLE_ID: &str = "t1";
/// Pseudo-id of the sheet's event date, for the same reason: a sentence that only states the date (see
/// `system_prompts/verifier.md`) has no fact to cite.
pub const DATE_ID: &str = "d1";
const ABBREVIATIONS: &[&str] = &[
    "jr", "sr", "dr", "mr", "vs", "st", "sra", "sres", "etc", "ee", "uu", "a.m", "p.m",
];

/// Splits a draft body (markdown) into checkable sentences: headings, bullets and table rows are
/// cleaned; table separators, table headers and empty lines are dropped.
pub fn split_sentences(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let lines: Vec<&str> = body.lines().map(str::trim).collect();
    // Column labels of the table being read: a row means nothing without them ("Cooper Flagg · 48 · 7 · 8").
    let mut header: Vec<String> = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if !line.starts_with('|') {
            header.clear();
        }
        if line.is_empty() || line.chars().all(|c| matches!(c, '|' | '-' | ':' | ' ')) {
            continue;
        }
        // The header row of a Markdown table is a label row, not a claim (story 308: "Jugador · Puntos · …"
        // was flagged as an unsupported sentence). Its numbers and names are still checked by Verification A
        // on the whole body; only the verdict request to B skips it.
        if is_table_header(&lines, i) {
            header = cells(line);
            continue;
        }
        // Sub-headings (`## …`) are labels that assert nothing; the `# ` headline is checked.
        if line.starts_with("##") {
            continue;
        }
        if line.starts_with('|') && header.len() > 1 {
            let row = cells(line);
            if row.len() == header.len() {
                // First column names the row; the others are "Label: value".
                let mut parts = vec![row[0].clone()];
                parts.extend(
                    header[1..]
                        .iter()
                        .zip(&row[1..])
                        .map(|(h, c)| format!("{h}: {c}")),
                );
                split_line(&parts.join(" · "), &mut out);
                continue;
            }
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

/// The trimmed cells of a Markdown table row.
fn cells(line: &str) -> Vec<String> {
    line.trim_matches('|')
        .split('|')
        .map(|c| c.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect()
}

/// A Markdown table header (`| Stat | … |` immediately above a `| :--- |` separator row) is a label row.
fn is_table_header(lines: &[&str], i: usize) -> bool {
    lines[i].starts_with('|')
        && lines.get(i + 1).is_some_and(|l| {
            l.contains('|') && l.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
        })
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
    // "P.J." / "T.J.": every dot-separated part is one capital.
    let initials = word
        .split('.')
        .all(|p| p.chars().count() == 1 && p.chars().all(char::is_uppercase));
    initials || ABBREVIATIONS.contains(&w.as_str())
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
    // The headline and the event date carry ids (`t1`, `d1`) so a sentence supported only by them can name an
    // id: the merge step flags every `supported` verdict with no valid id (ADR 018).
    let date = match sheet.event_date.as_deref() {
        Some(d) => format!("DATE {DATE_ID}: {d}"),
        None => "DATE: (unknown)".to_string(),
    };
    let title = if sheet.factual_headline.is_empty() {
        "TITLE: (none)".to_string()
    } else {
        format!("TITLE {TITLE_ID}: {}", sheet.factual_headline)
    };
    format!(
        "FACT SHEET:\n{}\n{}\n{}\nSENTENCES:\n{}",
        date,
        title,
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
    let mut known: HashSet<&str> = sheet
        .facts
        .iter()
        .map(|f| f.id.as_str())
        .chain(sheet.quotes.iter().map(|q| q.id.as_str()))
        .collect();
    if !sheet.factual_headline.is_empty() {
        known.insert(TITLE_ID);
    }
    if sheet.event_date.is_some() {
        known.insert(DATE_ID);
    }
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

/// Most flagged sentences re-asked per draft; beyond it the flags stand (a draft that bad goes to a human anyway).
const MAX_RECHECKS: usize = 6;

/// Asks the verifier model for the verdicts of a draft body, then re-asks each flagged sentence on its own
/// (with the title line, which the prompt reads as the title). With the whole draft in context the small
/// verifier flags sentences that join two facts, and different ones on each run; on its own the same sentence is
/// judged right. A flag stands unless the second look finds it `supported` with valid ids (ADR 018 amendment).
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
    let ask = |list: Vec<String>| {
        let system = &system;
        async move {
            // A cap, not a target: reasoning models (cloud gpt-oss) spend part of it thinking before the JSON.
            let max_tokens = u32::try_from(list.len() * 110 + 600)
                .unwrap_or(5000)
                .min(5000);
            let answer = ollama
                .chat_json(&ChatRequest {
                    model,
                    system: system.trim(),
                    user: &user_prompt(sheet, &list),
                    schema: &schema(),
                    temperature: 0.0,
                    max_tokens,
                })
                .await?;
            build_results(&answer.json, &list, sheet)
        }
    };
    let mut results = ask(sentences.clone()).await?;
    let flagged: Vec<usize> = results
        .iter()
        // Not the title: its rule is looser (a shortening of t1 is fine) and on its own a title with an added
        // qualifier was cleared (headline trap `invented_title_qualifier`).
        .filter(|r| r.flagged && r.n > 1)
        .map(|r| r.n - 1)
        .take(MAX_RECHECKS)
        .collect();
    for i in flagged {
        let list = recheck_list(&sentences, i);
        let again = ask(list.clone()).await?;
        if let Some(second) = again.get(list.len() - 1) {
            apply_recheck(&mut results[i], second);
        }
    }
    Ok(results)
}

/// The sentences of a second look at sentence `i` (never the title): the title line first, since the prompt
/// judges line 1 as the title, then the sentence.
fn recheck_list(sentences: &[String], i: usize) -> Vec<String> {
    vec![sentences[0].clone(), sentences[i].clone()]
}

/// A flag is lifted only by a second `supported` verdict with valid fact ids; the result keeps both reasons.
fn apply_recheck(first: &mut SentenceResult, second: &SentenceResult) {
    if second.flagged {
        return;
    }
    first.reason = format!(
        "cleared on recheck ({}); first look: {:?}, {}",
        second.reason, first.verdict, first.reason
    );
    first.verdict = Verdict::Supported;
    first.fact_ids = second.fact_ids.clone();
    first.flagged = false;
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
                "Curry · Puntos: 28",
            ]
        );
    }

    /// Only a header row (a `|` line right above a separator) is a label; a `|` line on its own is still a claim,
    /// so the skip cannot hide an invented table sentence.
    #[test]
    fn a_pipe_line_without_a_separator_is_still_a_sentence() {
        assert_eq!(split_sentences("| Curry | 28 |"), vec!["Curry · 28"]);
        assert_eq!(
            split_sentences("| Jugador | Puntos |\n| Curry | 28 |"),
            vec!["Jugador · Puntos", "Curry · 28"]
        );
    }

    #[test]
    fn a_flag_is_lifted_only_by_a_supported_recheck_with_ids() {
        let sentences: Vec<String> = ["# T", "a", "b"].map(String::from).to_vec();
        assert_eq!(recheck_list(&sentences, 2), vec!["# T", "b"]);
        let flag = |verdict, ids: &[&str], flagged| SentenceResult {
            n: 3,
            sentence: "b".into(),
            verdict,
            fact_ids: ids.iter().map(|s| s.to_string()).collect(),
            reason: "r".into(),
            flagged,
        };
        let mut first = flag(Verdict::Unsupported, &["k16"], true);
        apply_recheck(&mut first, &flag(Verdict::Unsupported, &[], true));
        assert!(
            first.flagged && first.verdict == Verdict::Unsupported,
            "a confirmed flag stands"
        );
        apply_recheck(
            &mut first,
            &flag(Verdict::Supported, &["f11", "k16"], false),
        );
        assert!(!first.flagged && first.verdict == Verdict::Supported);
        assert_eq!(first.fact_ids, ["f11", "k16"]);
        assert!(
            first.reason.starts_with("cleared on recheck") && first.reason.contains("Unsupported")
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
        assert!(p.contains("TITLE: (none)"));
        assert!(p.contains("DATE: (unknown)"));
    }

    #[test]
    fn prompt_carries_the_sheet_headline_as_title() {
        let mut s = sheet();
        s.factual_headline = "Curry anota 28 ante los Pelicans".into();
        let p = user_prompt(&s, &["Curry anota 28.".into()]);
        assert!(p.contains("TITLE t1: Curry anota 28 ante los Pelicans"));
    }

    /// A title that only the sheet headline supports can name `t1`; the id is accepted only when there is a
    /// headline, so an empty sheet cannot launder an unproven title.
    #[test]
    fn the_headline_id_supports_a_title_only_when_it_exists() {
        let answer = json!({"items": [{"n": 1, "reason": "title", "verdict": "supported", "fact_ids": ["t1"]}]});
        let mut s = sheet();
        s.factual_headline = "Curry anota 28 ante los Pelicans".into();
        let r = build_results(&answer, &["El gran partido de Curry.".into()], &s).unwrap();
        assert!(!r[0].flagged);
        let r = build_results(&answer, &["El gran partido de Curry.".into()], &sheet()).unwrap();
        assert!(r[0].flagged);
        assert!(r[0].fact_ids.is_empty());
    }

    /// Same rule for the event date: `d1` counts only when the sheet has one, and the prompt shows the id.
    #[test]
    fn the_date_id_supports_a_sentence_only_when_it_exists() {
        let answer = json!({"items": [{"n": 1, "reason": "date", "verdict": "supported", "fact_ids": ["d1"]}]});
        let mut s = sheet();
        s.event_date = Some("2026-12-07".into());
        assert!(user_prompt(&s, &["x".into()]).contains("DATE d1: 2026-12-07"));
        let r = build_results(
            &answer,
            &["Curry anotó 28 el 7 de diciembre de 2026.".into()],
            &s,
        )
        .unwrap();
        assert!(!r[0].flagged);
        let r = build_results(&answer, &["Curry anotó 28.".into()], &sheet()).unwrap();
        assert!(r[0].flagged);
    }

    /// A table row is judged with its column labels, and "P.J." is an initial, not a sentence end.
    #[test]
    fn table_rows_carry_their_labels_and_initials_do_not_split() {
        let body = "| Jugador | Puntos | Rebotes |\n| :--- | :---: | :---: |\n| Cooper Flagg | 48 | 7 |\n\nPor Dallas, Kyrie Irving y P.J. Washington fueron baja. Siguió A.J. Green.";
        assert_eq!(
            split_sentences(body),
            vec![
                "Cooper Flagg · Puntos: 48 · Rebotes: 7",
                "Por Dallas, Kyrie Irving y P.J. Washington fueron baja.",
                "Siguió A.J. Green.",
            ]
        );
    }
}
