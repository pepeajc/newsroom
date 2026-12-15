//! Verification A (PLAN §6, ADR 017): deterministic checks of a draft against its fact sheet.
//! Numbers, quoted text, proper nouns and rumour attribution. No LLM here; the sentence-level
//! verdicts of Verification B live in the same module (later step).
//!
//! The writer only sees [`crate::writer::writer_view`], so that is also what the draft is checked
//! against: fact texts, subjects, teams, attributions, quotes, headline and event date (plus the
//! area glossary, allowed vocabulary and the names of the area KB).

use crate::config::Glossary;
use crate::facts::{FactSheet, norm, norm_span, num_variants, number_set};
use crate::verifier_b::SentenceResult;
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

/// Vocabulary a draft may use for capitalised words: words of the sheet, of the glossary and of the area KB
/// (`known`, see [`kb_vocabulary`]).
fn allowed_words(
    sheet: &FactSheet,
    glossary: &Glossary,
    known: &HashSet<String>,
) -> HashSet<String> {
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
    let mut out: HashSet<String> = texts.iter().flat_map(|t| words(t)).collect();
    out.extend(known.iter().cloned());
    out
}

/// Proper nouns the area KB knows (card names, aliases and nicknames, folded), so a draft may use a nickname
/// the fact sheet does not carry ("Wemby") without a false alarm. Verification A still checks every number and
/// quote, and Verification B the claim itself, so a known name is not a licence to invent facts.
///
/// A missing area KB is not fatal (the KB data is local, ADR 011): it only narrows the vocabulary to the sheet.
pub fn kb_vocabulary(cfg: &crate::config::Config, area: &crate::config::Area) -> HashSet<String> {
    let kb = match crate::kb::Kb::load(&cfg.root, area.id()) {
        Ok(kb) => kb,
        Err(e) => {
            println!("Verification A: no KB vocabulary, names must come from the sheet ({e:#})");
            return HashSet::new();
        }
    };
    kb.cards
        .iter()
        .flat_map(|c| c.terms())
        .flat_map(|(t, _)| words(t))
        .collect()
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

/// Capitalised words that are not the first word of a sentence and appear nowhere in the sheet, the glossary
/// or the area KB vocabulary.
fn check_proper_nouns(
    body: &str,
    sheet: &FactSheet,
    glossary: &Glossary,
    known: &HashSet<String>,
    issues: &mut Vec<Issue>,
) {
    let allowed = allowed_words(sheet, glossary, known);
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

/// Runs Verification A on a draft (`body` = headline + text, without front matter). `known` is the area KB
/// vocabulary ([`kb_vocabulary`]); pass an empty set when there is no KB.
pub fn check_draft(
    body: &str,
    sheet: &FactSheet,
    glossary: &Glossary,
    known: &HashSet<String>,
    on: Switches,
) -> Vec<Issue> {
    let mut issues = Vec::new();
    if on.numbers {
        check_numbers(body, sheet, &mut issues);
    }
    if on.quotes {
        check_quotes(body, sheet, &mut issues);
    }
    if on.proper_nouns {
        check_proper_nouns(body, sheet, glossary, known, &mut issues);
    }
    check_rumours(body, sheet, &mut issues);
    issues
}

/// Result of verifying one draft body (A + B).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Report {
    pub issues: Vec<Issue>,
    /// Empty when the LLM step did not run.
    pub sentences: Vec<SentenceResult>,
}

impl Report {
    pub fn flagged(&self) -> Vec<&SentenceResult> {
        self.sentences.iter().filter(|r| r.flagged).collect()
    }

    /// Passes when no deterministic issue remains and at most `max_flagged` sentences are flagged.
    pub fn passes(&self, max_flagged: u32) -> bool {
        self.issues.is_empty() && self.flagged().len() <= max_flagged as usize
    }

    /// The concrete problems, phrased for the writer's retry.
    pub fn problems(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .issues
            .iter()
            .map(|i| format!("{:?} `{}`: {}", i.check, i.item, i.detail))
            .collect();
        out.extend(self.flagged().iter().map(|r| {
            format!(
                "sentence \"{}\" is {:?}: {}",
                r.sentence, r.verdict, r.reason
            )
        }));
        out
    }

    /// Markdown report attached next to the draft.
    pub fn markdown(&self, status: &str, attempts: u32) -> String {
        let mut s = format!(
            "# Verification report\n\nStatus: **{status}** after {attempts} attempt(s).\n\n"
        );
        s.push_str(&format!(
            "## Deterministic checks ({} issue(s))\n\n",
            self.issues.len()
        ));
        for i in &self.issues {
            s.push_str(&format!("- {:?} `{}` — {}\n", i.check, i.item, i.detail));
        }
        s.push_str(&format!(
            "\n## Sentence verdicts ({}/{} flagged)\n\n",
            self.flagged().len(),
            self.sentences.len()
        ));
        for r in &self.sentences {
            s.push_str(&format!(
                "- #{} {:?}{} {} — {} [{}]\n",
                r.n,
                r.verdict,
                if r.flagged { " FLAGGED" } else { "" },
                r.sentence,
                r.reason,
                r.fact_ids.join(", ")
            ));
        }
        s
    }
}

fn switches(cfg: &crate::config::Config) -> Switches {
    let v = &cfg.global.verification;
    Switches {
        numbers: v.check_numbers,
        quotes: v.check_quotes,
        proper_nouns: v.check_proper_nouns,
    }
}

/// Verification A, then B when `ollama` is given.
pub async fn verify_text(
    cfg: &crate::config::Config,
    area: &crate::config::Area,
    ollama: Option<&crate::llm::Llm>,
    known: &HashSet<String>,
    body: &str,
    sheet: &FactSheet,
    model: &crate::config::ModelSpec,
) -> anyhow::Result<Report> {
    let issues = check_draft(body, sheet, &area.glossary, known, switches(cfg));
    let sentences = match ollama {
        Some(o) => crate::verifier_b::verify_body(cfg, area, o, body, sheet, model).await?,
        None => vec![],
    };
    Ok(Report { issues, sentences })
}

fn print_report(r: &Report) {
    println!(
        "    {} deterministic issue(s), {}/{} sentence(s) flagged",
        r.issues.len(),
        r.flagged().len(),
        r.sentences.len()
    );
    for i in &r.issues {
        println!("      {:?}: {} — {}", i.check, i.item, i.detail);
    }
    for s in r.flagged() {
        println!(
            "      #{} {:?}: {} — {}",
            s.n, s.verdict, s.sentence, s.reason
        );
    }
}

/// A draft must stay inside its writer's `word_range` to be published (ADR 017 amendment): the range is a form
/// rule of the profile, and faithfulness rule 6 forbids padding a short draft to reach it, so an out-of-range
/// draft is not retried — it goes to a human.
fn length_ok(range: [u32; 2], words: usize) -> bool {
    (range[0]..=range[1]).contains(&(words as u32))
}

/// `verify --area <id> [--all] [--no-llm]`. With the LLM: verify, retry the writer with the concrete
/// problems up to `writer_retries` times, store `verified`/`needs_review`, attempts and report, rewrite the
/// front matter and attach `<draft>.report.md`. Without it: deterministic checks printed, nothing stored.
#[allow(clippy::too_many_arguments)]
pub async fn run(
    cfg: &crate::config::Config,
    area: &crate::config::Area,
    db: &crate::db::Db,
    ollama: Option<&crate::llm::Llm>,
    all: bool,
    story: Option<i64>,
    model_override: Option<&crate::config::ModelSpec>,
) -> anyhow::Result<()> {
    use anyhow::Context;
    let v = &cfg.global.verification;
    let model = model_override.unwrap_or(&cfg.global.models.verifier);
    let mut rows = db.drafts_of_area(area.id(), !all)?;
    if let Some(id) = story {
        rows.retain(|r| r.story_id == id);
    }
    let known = kb_vocabulary(cfg, area);
    println!("Verify: {} drafts.", rows.len());
    for row in rows {
        let path = cfg.root.join(&row.file_path);
        let mut text = std::fs::read_to_string(&path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        let sheet: FactSheet =
            serde_json::from_str(&row.sheet).context("stored fact sheet is not valid JSON")?;
        let writer = area.writer(&row.writer_id)?;
        println!(
            "- {} [{}] {}",
            row.file_path, row.writer_id, row.verification
        );
        let started = std::time::Instant::now();
        let mut attempts = 1;
        let mut report;
        loop {
            let (_, body) = crate::writer::split_front_matter(&text);
            report = verify_text(cfg, area, ollama, &known, body, &sheet, model).await?;
            print_report(&report);
            let (Some(ollama), false) = (ollama, report.passes(v.max_unsupported_claims)) else {
                break;
            };
            if attempts > v.writer_retries {
                break;
            }
            let (title, body) = crate::writer::split_draft(body);
            let title = title.unwrap_or_else(|| sheet.factual_headline.clone());
            println!(
                "    retry {attempts}: rewriting with {} problem(s)",
                report.problems().len()
            );
            let (t, b) = crate::writer::rewrite(
                cfg,
                area,
                ollama,
                writer,
                &sheet,
                &title,
                &body,
                &report.problems(),
            )
            .await?;
            text = crate::writer::patch_draft(&text, &t, &b, "pending");
            std::fs::write(&path, &text)?;
            attempts += 1;
        }
        if ollama.is_none() {
            continue;
        }
        let (_, body) = crate::writer::split_front_matter(&text);
        let (t, b) = crate::writer::split_draft(body);
        // Length is a form rule of the writer profile, and faithfulness rule 6 forbids padding a short draft to
        // reach it, so an out-of-range draft is not retried: it goes to a human as `needs_review`.
        let words = crate::writer::word_count(&b);
        let [min, max] = writer.word_range;
        let in_range = length_ok(writer.word_range, words);
        let status = if report.passes(v.max_unsupported_claims) && in_range {
            "verified"
        } else {
            "needs_review"
        };
        if !in_range {
            println!(
                "    length: {words} words, outside the {} range ({min}–{max})",
                writer.id
            );
        }
        text = crate::writer::patch_draft(&text, &t.unwrap_or_default(), &b, status);
        std::fs::write(&path, &text)?;
        let mut md = report.markdown(status, attempts);
        if !in_range {
            md.push_str(&format!(
                "\n## Length\n\n{words} words: outside the `{}` range ({min}–{max}).\n",
                writer.id
            ));
        }
        std::fs::write(path.with_extension("report.md"), md)?;
        db.save_verification(
            row.story_id,
            &row.writer_id,
            status,
            attempts,
            &serde_json::to_string(&report)?,
        )?;
        println!(
            "    => {status} ({attempts} attempt(s), {:.0} s)",
            started.elapsed().as_secs_f64()
        );
    }
    Ok(())
}

#[derive(Deserialize)]
struct EvalFile {
    /// Fact sheet JSON shared by all cases (path relative to the labelled file's folder).
    sheet: String,
    cases: Vec<EvalCase>,
}

#[derive(Deserialize)]
struct EvalCase {
    name: String,
    /// `clean` (must pass) or `flagged` (a trap: A or B must flag something).
    expect: String,
    draft: String,
}

/// `verify --area <id> --labelled <file>`: runs A + B on labelled drafts (traps and clean ones) against a
/// fixed fact sheet and reports recall on traps and false alarms on clean drafts. No DB access.
pub async fn eval_labelled(
    cfg: &crate::config::Config,
    area: &crate::config::Area,
    ollama: Option<&crate::llm::Llm>,
    file: &std::path::Path,
    model_override: Option<&crate::config::ModelSpec>,
) -> anyhow::Result<()> {
    use anyhow::Context;
    let model = model_override.unwrap_or(&cfg.global.models.verifier);
    let eval: EvalFile = toml::from_str(
        &std::fs::read_to_string(file)
            .with_context(|| format!("cannot read {}", file.display()))?,
    )?;
    let sheet_path = file
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."))
        .join(&eval.sheet);
    let sheet: FactSheet = serde_json::from_str(
        &std::fs::read_to_string(&sheet_path)
            .with_context(|| format!("cannot read {}", sheet_path.display()))?,
    )?;
    let (mut traps, mut caught, mut clean, mut false_alarms) = (0, 0, 0, 0);
    let known = kb_vocabulary(cfg, area);
    for c in &eval.cases {
        let r = verify_text(cfg, area, ollama, &known, &c.draft, &sheet, model).await?;
        let flagged = !r.issues.is_empty() || !r.flagged().is_empty();
        let by = match (r.issues.is_empty(), r.flagged().is_empty()) {
            (false, false) => "A+B",
            (false, true) => "A",
            (true, false) => "B",
            (true, true) => "-",
        };
        let ok = flagged == (c.expect == "flagged");
        if c.expect == "flagged" {
            traps += 1;
            caught += usize::from(flagged);
        } else {
            clean += 1;
            false_alarms += usize::from(flagged);
        }
        println!(
            "{} {:<22} expect {:<8} flagged by {by}",
            if ok { "ok  " } else { "FAIL" },
            c.name,
            c.expect
        );
        if !ok {
            print_report(&r);
        }
    }
    println!(
        "Traps caught: {caught}/{traps}. False alarms on clean drafts: {false_alarms}/{clean}."
    );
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
            &HashSet::new(),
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
            &HashSet::new(),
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

    /// A nickname the sheet does not carry ("Wemby") is a false alarm when the area KB knows it; the same word
    /// without the KB vocabulary is still flagged, so the check keeps catching invented names.
    #[test]
    fn area_kb_vocabulary_covers_a_nickname_the_sheet_does_not_carry() {
        let body = "Stephen Curry anotó 28 puntos y Wemby repartió asistencias.";
        assert_eq!(kinds(&run(body)), vec![(Check::ProperNoun, "Wemby")]);
        let known: HashSet<String> = ["wemby".to_string()].into_iter().collect();
        let issues = check_draft(
            body,
            &sheet(),
            &Glossary::default(),
            &known,
            Switches {
                numbers: true,
                quotes: true,
                proper_nouns: true,
            },
        );
        assert_eq!(issues, vec![]);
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

    fn result(n: usize, verdict: crate::verifier_b::Verdict, flagged: bool) -> SentenceResult {
        SentenceResult {
            n,
            sentence: format!("s{n}"),
            verdict,
            fact_ids: vec![],
            reason: "why".into(),
            flagged,
        }
    }

    #[test]
    fn report_passes_and_lists_problems() {
        use crate::verifier_b::Verdict::*;
        let mut r = Report {
            issues: vec![],
            sentences: vec![result(1, Supported, false), result(2, Unsupported, true)],
        };
        assert!(!r.passes(0));
        assert!(r.passes(1));
        assert_eq!(r.problems(), vec!["sentence \"s2\" is Unsupported: why"]);
        r.issues.push(Issue {
            check: Check::Number,
            item: "38".into(),
            detail: "d".into(),
        });
        assert!(!r.passes(5));
        assert!(r.problems()[0].starts_with("Number `38`"));
        assert!(r.markdown("needs_review", 2).contains("2 attempt(s)"));
    }

    /// The length gate of `verify`: inside the writer's `word_range` only; the bounds are inclusive and a draft
    /// outside them is not retried (faithfulness rule 6 forbids padding), it goes to a human.
    #[test]
    fn length_gate_uses_the_writer_range() {
        assert!(!length_ok([150, 500], 128));
        assert!(length_ok([150, 500], 150));
        assert!(length_ok([150, 500], 500));
        assert!(!length_ok([150, 500], 501));
    }

    #[test]
    fn switches_turn_checks_off() {
        let issues = check_draft(
            "Curry anotó 99 puntos y Klay Thompson también.",
            &sheet(),
            &Glossary::default(),
            &HashSet::new(),
            Switches {
                numbers: false,
                quotes: false,
                proper_nouns: false,
            },
        );
        assert_eq!(issues, vec![]);
    }

    /// The shared labelled batteries must stay well formed: unique names, known expectations, a sheet with a
    /// headline (the title rule of ADR 018 needs it) and every draft starting with its title line.
    #[test]
    fn labelled_batteries_are_well_formed() {
        for (file, want_traps, want_clean) in [
            ("tests/eval/nba/verifier.toml", 9, 2),
            ("tests/eval/nba/verifier_headlines.toml", 1, 1),
        ] {
            let path = std::path::Path::new(file);
            let eval: EvalFile =
                toml::from_str(&std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{file}: {e}")))
                    .unwrap_or_else(|e| panic!("{file}: {e}"));
            let sheet: FactSheet = serde_json::from_str(
                &std::fs::read_to_string(path.parent().unwrap().join(&eval.sheet))
                    .unwrap_or_else(|e| panic!("{file}: {e}")),
            )
            .unwrap_or_else(|e| panic!("{file}: {e}"));
            assert!(!sheet.factual_headline.is_empty(), "{file}: no headline");
            let mut names = HashSet::new();
            for c in &eval.cases {
                assert!(names.insert(c.name.clone()), "{file}: duplicate {}", c.name);
                assert!(
                    matches!(c.expect.as_str(), "clean" | "flagged"),
                    "{}: unknown expectation {}",
                    c.name,
                    c.expect
                );
                assert!(c.draft.starts_with("# "), "{}: no title line", c.name);
            }
            let traps = eval.cases.iter().filter(|c| c.expect == "flagged").count();
            assert_eq!(
                (traps, eval.cases.len() - traps),
                (want_traps, want_clean),
                "{file}: update this test and the notes together"
            );
        }
    }
}
