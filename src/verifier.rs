//! Verification A (PLAN §6, ADR 017): deterministic checks of a draft against its fact sheet.
//! Numbers, quoted text, proper nouns and rumour attribution. No LLM here; the sentence-level
//! verdicts of Verification B live in the same module (later step).
//!
//! The writer only sees [`crate::writer::writer_view`], so that is also what the draft is checked
//! against: fact texts, subjects, teams, attributions, quotes, headline and event date (plus the
//! area glossary and allowed vocabulary).

use crate::config::Glossary;
use crate::facts::{FactSheet, norm, norm_span, num_variants, number_set};
use jiff::civil::Date;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use unicode_normalization::UnicodeNormalization;

/// Quotes shorter than this many words are scare quotes or terms, not quotations.
const MIN_QUOTE_WORDS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Check {
    Number,
    Quote,
    ProperNoun,
    RumourAttribution,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Issue {
    pub check: Check,
    /// The offending number, quote or word.
    pub item: String,
    pub detail: String,
}

/// Which checks run (`[verification]` in `global.toml`).
#[derive(Debug, Clone, Copy)]
pub struct Switches {
    pub numbers: bool,
    pub quotes: bool,
    pub proper_nouns: bool,
}

/// Lowercase, no diacritics, for word comparison (`Dončić` = `doncic`).
fn fold(s: &str) -> String {
    norm(s)
        .nfd()
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .collect()
}

fn words(s: &str) -> impl Iterator<Item = String> + '_ {
    s.split(|c: char| !c.is_alphanumeric() && c != '\'' && c != '-')
        .map(|w| fold(w.trim_matches(['\'', '-'])))
        .filter(|w| !w.is_empty())
}

/// Numbers allowed in a draft: those of the sheet (every spelling, number words included), the parts of
/// its dates and the quotes.
fn allowed_numbers(sheet: &FactSheet) -> HashSet<String> {
    let mut corpus = vec![sheet.factual_headline.clone()];
    for f in &sheet.facts {
        corpus.extend([f.text.clone(), f.subject.clone(), f.team.clone()]);
        corpus.extend(f.attribution.clone());
        // K facts carry their own date (`2024`, `2024-05`, `2024-05-17`).
        corpus.extend(f.date.clone());
    }
    for q in &sheet.quotes {
        corpus.extend([q.original_text.clone(), q.translation.clone()]);
    }
    corpus.extend(sheet.event_date.clone());
    let mut out = HashSet::new();
    for text in &corpus {
        out.extend(number_set(text, true));
        // ISO dates are skipped by the tokenizer; their parts are allowed.
        for part in text.split(|c: char| !c.is_ascii_digit() && c != '-') {
            if let Ok(d) = part.parse::<Date>() {
                out.extend(num_variants(&d.year().to_string()));
                out.extend(num_variants(&d.month().to_string()));
                out.extend(num_variants(&d.day().to_string()));
            }
        }
    }
    out
}

/// Vocabulary a draft may use for capitalised words: words of the sheet and of the glossary.
fn allowed_words(sheet: &FactSheet, glossary: &Glossary) -> HashSet<String> {
    let mut texts: Vec<&str> = vec![&sheet.factual_headline];
    for f in &sheet.facts {
        texts.extend([f.text.as_str(), f.subject.as_str(), f.team.as_str()]);
        texts.extend(f.attribution.as_deref());
    }
    for q in &sheet.quotes {
        texts.extend([
            q.speaker.as_str(),
            q.original_text.as_str(),
            q.translation.as_str(),
        ]);
    }
    for (k, v) in &glossary.terms {
        texts.extend([k.as_str(), v.as_str()]);
    }
    texts.extend(glossary.allowed_vocabulary.list.iter().map(String::as_str));
    texts.iter().flat_map(|t| words(t)).collect()
}

/// Text between quotation marks (`"…"`, `“…”`, `«…»`) with at least [`MIN_QUOTE_WORDS`] words.
pub fn quoted_spans(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut open: Option<(char, String)> = None;
    for c in text.chars() {
        match (&mut open, c) {
            (None, '"' | '“' | '«') => open = Some((c, String::new())),
            (Some((o, buf)), '"' | '”' | '»')
                if c == '"' && *o == '"' || c == '”' && *o == '“' || c == '»' && *o == '«' =>
            {
                if buf.split_whitespace().count() >= MIN_QUOTE_WORDS {
                    out.push(buf.clone());
                }
                open = None;
            }
            (Some((_, buf)), c) => buf.push(c),
            _ => {}
        }
    }
    out
}

fn check_quotes(body: &str, sheet: &FactSheet, issues: &mut Vec<Issue>) {
    for span in quoted_spans(body) {
        let s = norm_span(&span);
        let ok = sheet.quotes.iter().any(|q| {
            let (o, t) = (norm_span(&q.original_text), norm_span(&q.translation));
            [o, t]
                .iter()
                .any(|x| !x.is_empty() && (x.contains(&s) || s.contains(x.as_str())))
        });
        // A phrase the sheet itself quotes inside a fact text is a sourced quotation too.
        let in_fact = sheet.facts.iter().any(|f| norm(&f.text).contains(&s));
        if !ok && !in_fact {
            issues.push(Issue {
                check: Check::Quote,
                item: span,
                detail: "quoted text matches no quote of the fact sheet (original or translation)"
                    .into(),
            });
        }
    }
}

fn check_numbers(body: &str, sheet: &FactSheet, issues: &mut Vec<Issue>) {
    let allowed = allowed_numbers(sheet);
    for n in crate::facts::unsupported_numbers(body, &allowed) {
        issues.push(Issue {
            check: Check::Number,
            item: n,
            detail: "number not present in the fact sheet".into(),
        });
    }
}

/// Capitalised words that are not the first word of a sentence and appear nowhere in the sheet.
fn check_proper_nouns(body: &str, sheet: &FactSheet, glossary: &Glossary, issues: &mut Vec<Issue>) {
    let allowed = allowed_words(sheet, glossary);
    let mut seen = HashSet::new();
    let mut sentence_start = true;
    let mut word = String::new();
    let mut flush = |word: &mut String, start: bool, issues: &mut Vec<Issue>| {
        let w = std::mem::take(word);
        let w = w.trim_matches(['\'', '-']);
        let first = w.chars().next();
        if first.is_some_and(char::is_uppercase) && !start && w.chars().count() > 1 {
            let f = fold(w);
            if !allowed.contains(&f) && seen.insert(f) {
                issues.push(Issue {
                    check: Check::ProperNoun,
                    item: w.to_string(),
                    detail: "capitalised word not present in the fact sheet or glossary".into(),
                });
            }
        }
    };
    let mut prev_was_word = false;
    for c in body.chars() {
        if c.is_alphanumeric() || (prev_was_word && (c == '\'' || c == '-')) {
            word.push(c);
            prev_was_word = true;
            continue;
        }
        if prev_was_word {
            flush(&mut word, sentence_start, issues);
            sentence_start = false;
            prev_was_word = false;
        }
        // A sentence (or line, bullet, table cell) ends here: the next word is capitalised by grammar.
        if matches!(
            c,
            '.' | '!' | '?' | '\n' | '|' | '¿' | '¡' | ':' | '"' | '“' | '«'
        ) {
            sentence_start = true;
        }
    }
    if prev_was_word {
        flush(&mut word, sentence_start, issues);
    }
}

/// A rumour used in the draft must keep its attribution. "Used" = most significant words of the rumour
/// text appear in the draft; "kept" = the attribution's significant words appear in the draft.
fn check_rumours(body: &str, sheet: &FactSheet, issues: &mut Vec<Issue>) {
    let draft: HashSet<String> = words(body).collect();
    let significant =
        |s: &str| -> Vec<String> { words(s).filter(|w| w.chars().count() >= 5).collect() };
    for f in sheet.facts.iter().filter(|f| f.kind == "rumour") {
        let Some(attr) = f.attribution.as_deref().filter(|a| !a.trim().is_empty()) else {
            continue;
        };
        let body_words = significant(&f.text);
        if body_words.is_empty() {
            continue;
        }
        let hits = body_words.iter().filter(|w| draft.contains(*w)).count();
        if hits * 2 < body_words.len() {
            continue; // rumour not used
        }
        let attr_words = significant(attr);
        if !attr_words.is_empty() && !attr_words.iter().any(|w| draft.contains(w)) {
            issues.push(Issue {
                check: Check::RumourAttribution,
                item: f.id.clone(),
                detail: format!("rumour {} is used without its attribution ({attr})", f.id),
            });
        }
    }
}

/// Runs Verification A on a draft (`body` = headline + text, without front matter).
pub fn check_draft(body: &str, sheet: &FactSheet, glossary: &Glossary, on: Switches) -> Vec<Issue> {
    let mut issues = Vec::new();
    if on.numbers {
        check_numbers(body, sheet, &mut issues);
    }
    if on.quotes {
        check_quotes(body, sheet, &mut issues);
    }
    if on.proper_nouns {
        check_proper_nouns(body, sheet, glossary, &mut issues);
    }
    check_rumours(body, sheet, &mut issues);
    issues
}

/// `verify --area <id> [--all]`: Verification A on the drafts of the area, printed (nothing stored yet).
pub fn run(
    cfg: &crate::config::Config,
    area: &crate::config::Area,
    db: &crate::db::Db,
    all: bool,
) -> anyhow::Result<()> {
    use anyhow::Context;
    let v = &cfg.global.verification;
    let on = Switches {
        numbers: v.check_numbers,
        quotes: v.check_quotes,
        proper_nouns: v.check_proper_nouns,
    };
    let rows = db.drafts_of_area(area.id(), !all)?;
    println!("Verify (deterministic): {} drafts.", rows.len());
    for row in rows {
        let path = cfg.root.join(&row.file_path);
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        let (_, body) = crate::writer::split_front_matter(&text);
        let sheet: FactSheet =
            serde_json::from_str(&row.sheet).context("stored fact sheet is not valid JSON")?;
        let issues = check_draft(body, &sheet, &area.glossary, on);
        println!(
            "- {} [{}] {}: {} issue(s)",
            row.file_path,
            row.writer_id,
            row.verification,
            issues.len()
        );
        for i in &issues {
            println!("    {:?}: {} — {}", i.check, i.item, i.detail);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::facts::{Fact, Quote};

    fn fact(id: &str, kind: &str, text: &str, subject: &str, team: &str) -> Fact {
        Fact {
            id: id.into(),
            kind: kind.into(),
            text: text.into(),
            subject: subject.into(),
            team: team.into(),
            scope: "game".into(),
            origin: "S".into(),
            evidence: String::new(),
            attribution: None,
            source_url: String::new(),
            numbers_outside_evidence: vec![],
            entity: None,
            date: None,
        }
    }

    fn sheet() -> FactSheet {
        let mut rumour = fact(
            "f3",
            "rumour",
            "Los Lakers exploran un traspaso por Zubac",
            "Lakers",
            "Los Angeles Lakers",
        );
        rumour.attribution = Some("Shams Charania de ESPN".into());
        FactSheet {
            factual_headline: "Curry anota 28 puntos ante los Pelicans".into(),
            event_date: Some("2026-12-07".into()),
            facts: vec![
                fact(
                    "f1",
                    "datum",
                    "Stephen Curry anotó 28 puntos en la victoria 112-108 de los Golden State Warriors",
                    "Stephen Curry",
                    "Golden State Warriors",
                ),
                fact(
                    "f2",
                    "datum",
                    "Los Warriors tienen un récord de 11-10",
                    "Warriors",
                    "Golden State Warriors",
                ),
                rumour,
            ],
            quotes: vec![Quote {
                id: "q1".into(),
                speaker: "Steve Kerr".into(),
                original_text: "We played with great energy tonight".into(),
                translation: "Jugamos con mucha energía esta noche".into(),
            }],
        }
    }

    fn run(body: &str) -> Vec<Issue> {
        check_draft(
            body,
            &sheet(),
            &Glossary::default(),
            Switches {
                numbers: true,
                quotes: true,
                proper_nouns: true,
            },
        )
    }

    fn kinds(issues: &[Issue]) -> Vec<(Check, &str)> {
        issues.iter().map(|i| (i.check, i.item.as_str())).collect()
    }

    #[test]
    fn faithful_draft_passes() {
        let body = "# Curry anota 28 puntos ante los Pelicans\n\nStephen Curry anotó 28 puntos en la victoria 112-108 de los \
                    Golden State Warriors este lunes 7 de diciembre de 2026. El equipo queda 11-10. Kerr dijo: \
                    \"Jugamos con mucha energía esta noche\". Según Shams Charania de ESPN, los Lakers exploran un traspaso por Zubac.";
        assert_eq!(run(body), vec![]);
    }

    #[test]
    fn altered_numbers_are_flagged() {
        let issues = run("Curry anotó 38 puntos en la victoria 112-109.");
        assert_eq!(
            kinds(&issues),
            vec![(Check::Number, "38"), (Check::Number, "109")]
        );
    }

    #[test]
    fn number_spelling_and_order_are_accepted() {
        assert_eq!(
            run("Los Warriors ganaron 108-112 con veintiocho puntos de Curry."),
            vec![]
        );
    }

    #[test]
    fn invented_quote_is_flagged_and_real_one_passes() {
        let issues = run("Kerr dijo: \"Estamos muy orgullosos de todo el equipo\".");
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].check, Check::Quote);
        assert_eq!(
            run("Kerr dijo: «Jugamos con mucha energía esta noche»."),
            vec![]
        );
        assert_eq!(
            run("Kerr dijo: \"We played with great energy tonight\"."),
            vec![]
        );
    }

    #[test]
    fn quote_kept_inside_a_fact_text_passes() {
        let mut sh = sheet();
        sh.facts[1].text = "Según Kerr, el equipo está 'en el filo de la navaja' ahora".into();
        let issues = check_draft(
            "Kerr dijo que están \"en el filo de la navaja\" ahora.",
            &sh,
            &Glossary::default(),
            Switches {
                numbers: true,
                quotes: true,
                proper_nouns: true,
            },
        );
        assert_eq!(issues, vec![]);
    }

    #[test]
    fn short_quotes_are_not_quotations() {
        assert_eq!(run("Los llamó \"el mejor equipo\" de la liga."), vec![]);
    }

    #[test]
    fn unknown_proper_noun_is_flagged_once() {
        let issues = run("Curry superó a Klay Thompson. Después Thompson habló.");
        assert_eq!(
            kinds(&issues),
            vec![(Check::ProperNoun, "Klay"), (Check::ProperNoun, "Thompson")]
        );
    }

    #[test]
    fn sentence_initial_and_accented_words_are_not_flagged() {
        assert_eq!(
            run("Ayer fue un gran día. Curry y los Warriors ganaron."),
            vec![]
        );
    }

    #[test]
    fn rumour_without_attribution_is_flagged() {
        let issues = run("Los Lakers exploran un traspaso por Zubac.");
        assert_eq!(kinds(&issues), vec![(Check::RumourAttribution, "f3")]);
    }

    #[test]
    fn unused_rumour_needs_no_attribution() {
        assert_eq!(run("Curry anotó 28 puntos."), vec![]);
    }

    #[test]
    fn switches_turn_checks_off() {
        let issues = check_draft(
            "Curry anotó 99 puntos y Klay Thompson también.",
            &sheet(),
            &Glossary::default(),
            Switches {
                numbers: false,
                quotes: false,
                proper_nouns: false,
            },
        );
        assert_eq!(issues, vec![]);
    }
}
