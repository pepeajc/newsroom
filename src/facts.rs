//! Facts agent (pipeline steps 5–7, docs/PLAN.md §1 and §6, ADR 005, ADR 014): downloads the body of an
//! approved article, tags its KB entities, asks the facts model for a fact sheet (JSON Schema) and checks
//! it deterministically. Only facts whose evidence is a literal span of the article survive.

use crate::config::{Area, Config, KbSettings, ModelSpec};
use crate::db::{Approved, Db};
use crate::fetcher::{self, Http, Item};
use crate::kb::Tagger;
use crate::kfacts;
use crate::llm::Llm;
use crate::ollama::ChatRequest;
use crate::scores;
use crate::writer::language_name;
use anyhow::{Context, Result, bail};
use jiff::civil::Date;
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use unicode_normalization::UnicodeNormalization;

pub const FACTS_PROMPT: &str = "system_prompts/facts.md";
/// Caps from ADR 005.
pub const MAX_FACTS: usize = 20;
pub const MAX_QUOTES: usize = 6;
pub const MAX_EVIDENCE_CHARS: usize = 200;
/// An evidence span shorter than this proves nothing.
const MIN_EVIDENCE_CHARS: usize = 4;
/// Article text sent to the model. With `num_ctx` 8192 and `MAX_TOKENS` of output this leaves room for
/// the prompt; what is cut is also what evidence is checked against.
pub const MAX_BODY_CHARS: usize = 12_000;
const MAX_TOKENS: u32 = 3500;
/// The event date must be this close to the publication date, or it is discarded. After: previews cover games up to
/// 72 h ahead, whose readers' day at noon can be 78 h away.
const DATE_WINDOW_BEFORE: SignedDuration = SignedDuration::from_hours(24 * 7);
const DATE_WINDOW_AFTER: SignedDuration = SignedDuration::from_hours(84);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fact {
    /// Assigned by code (`f1`, `f2`…): the model returned empty ids (ADR 005).
    pub id: String,
    pub kind: String,
    pub text: String,
    pub subject: String,
    pub team: String,
    pub scope: String,
    /// `S` (article) or `K` (KB card, step 2).
    pub origin: String,
    pub evidence: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attribution: Option<String>,
    pub source_url: String,
    /// Numbers of `text` found in the article but not in this fact's own evidence (for the verifier).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub numbers_outside_evidence: Vec<String>,
    /// K facts: id of the KB card the fact comes from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity: Option<String>,
    /// K facts: the card's own date (`YYYY[-MM[-DD]]`), or the day a relation was valid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Quote {
    pub id: String,
    pub speaker: String,
    pub original_text: String,
    pub translation: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FactSheet {
    pub factual_headline: String,
    /// `YYYY-MM-DD`, validated in code; `None` when the model's date is missing or implausible.
    pub event_date: Option<String>,
    pub facts: Vec<Fact>,
    pub quotes: Vec<Quote>,
}

/// Why something the model returned was left out of the sheet.
#[derive(Debug, Clone, PartialEq)]
pub struct Dropped {
    pub what: String,
    pub reason: String,
}

#[derive(Debug)]
pub struct Built {
    pub sheet: FactSheet,
    pub dropped: Vec<Dropped>,
}

/// The article the sheet is built from.
pub struct Input<'a> {
    pub title: &'a str,
    pub source: &'a str,
    pub url: &'a str,
    pub published: Timestamp,
    /// Already cut to `MAX_BODY_CHARS`.
    pub text: &'a str,
}

pub fn schema() -> Value {
    json!({
        "type": "object",
        "required": ["factual_headline", "event_date", "facts", "quotes"],
        "properties": {
            "factual_headline": {"type": "string"},
            "event_date": {"type": "string"},
            "facts": {
                "type": "array",
                "maxItems": MAX_FACTS,
                "items": {
                    "type": "object",
                    "required": ["kind", "text", "subject", "team", "scope", "evidence"],
                    "properties": {
                        "kind": {"type": "string", "enum": ["datum", "statement", "rumour", "context"]},
                        "text": {"type": "string"},
                        "subject": {"type": "string"},
                        "team": {"type": "string"},
                        "scope": {"type": "string", "enum": ["game", "season", "career", "other"]},
                        "evidence": {"type": "string", "maxLength": MAX_EVIDENCE_CHARS},
                        "attribution": {"type": "string"}
                    }
                }
            },
            "quotes": {
                "type": "array",
                "maxItems": MAX_QUOTES,
                "items": {
                    "type": "object",
                    "required": ["speaker", "original_text", "translation"],
                    "properties": {
                        "speaker": {"type": "string"},
                        "original_text": {"type": "string"},
                        "translation": {"type": "string"}
                    }
                }
            }
        }
    })
}

pub fn system_prompt(cfg: &Config, area: &Area) -> Result<String> {
    let path = cfg.root.join(FACTS_PROMPT);
    let template =
        fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?;
    Ok(template
        .replace("{{area_name}}", &area.settings.name)
        .replace(
            "{{output_language}}",
            language_name(&area.settings.output_language),
        )
        .trim()
        .to_string())
}

pub fn user_prompt(input: &Input) -> String {
    format!(
        "Publication date: {}\nSource: {}\nTitle: {}\n\nARTICLE:\n{}",
        utc_date(input.published),
        input.source,
        input.title,
        input.text
    )
}

/// Cuts `text` to at most `max` characters, at a paragraph boundary when there is one past the middle.
pub fn cut_body(text: &str, max: usize) -> &str {
    if text.chars().count() <= max {
        return text;
    }
    let end = text.char_indices().nth(max).map_or(text.len(), |(i, _)| i);
    let head = &text[..end];
    match head.rfind("\n\n") {
        Some(i) if i > end / 2 => &head[..i],
        _ => head,
    }
}

// ---------------------------------------------------------------- text checks (ported from the benchmark)

/// Comparison form: NFKC, lowercase, straight quotes and dashes, collapsed whitespace.
pub fn norm(s: &str) -> String {
    let s: String = s
        .nfkc()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            '‘' | '’' | '´' | '`' => '\'',
            '“' | '”' | '«' | '»' => '"',
            '–' | '—' => '-',
            c => c,
        })
        .collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Evidence or quote span: also strips wrapping quotes, ellipses and edge punctuation.
pub fn norm_span(s: &str) -> String {
    norm(s)
        .trim_matches(|c: char| " \"'.,;:…".contains(c))
        .to_string()
}

/// Longest stretch of the article an elided evidence ("a ... b") may cover.
const MAX_ELIDED_SPAN: usize = 400;
const MAX_FRAGMENTS: usize = 3;

/// `true` if `evidence` is a literal span of `source` (both from [`norm`]). The model often elides the
/// middle with "..."; that is accepted when every fragment is literal, long enough, in order and all of
/// them lie within `MAX_ELIDED_SPAN` characters (ADR 014 amendment).
pub fn evidence_in(source: &str, evidence: &str) -> bool {
    let trim = |f: &str| {
        f.trim_matches(|c: char| " \"'.,;:…".contains(c))
            .to_string()
    };
    let frags: Vec<String> = evidence
        .split("...")
        .map(trim)
        .filter(|f| !f.is_empty())
        .collect();
    if frags.is_empty() || frags.len() > MAX_FRAGMENTS {
        return false;
    }
    let mut from = 0;
    let mut first = None;
    for f in &frags {
        if f.chars().count() < MIN_EVIDENCE_CHARS {
            return false;
        }
        let Some(at) = source[from..].find(f.as_str()) else {
            return false;
        };
        let start = from + at;
        first.get_or_insert(start);
        from = start + f.len();
    }
    frags.len() == 1 || from - first.unwrap_or(from) <= MAX_ELIDED_SPAN
}

const NUM_WORDS: &[&str] = &[
    "zero cero",
    "one uno una un",
    "two dos",
    "three tres",
    "four cuatro",
    "five cinco",
    "six seis",
    "seven siete",
    "eight ocho",
    "nine nueve",
    "ten diez",
    "eleven once",
    "twelve doce",
    "thirteen trece",
    "fourteen catorce",
    "fifteen quince",
    "sixteen dieciséis",
    "seventeen diecisiete",
    "eighteen dieciocho",
    "nineteen diecinueve",
    "twenty veinte",
];

fn num_word(w: &str) -> Option<String> {
    NUM_WORDS
        .iter()
        .position(|group| group.split(' ').any(|x| x == w))
        .map(|i| i.to_string())
}

/// Number-like tokens (`28`, `28.5`, `1,000`, `112-108` → `112`, `108`), skipping ISO dates.
pub fn number_tokens(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_digit() {
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_digit() || chars[i] == '.' || chars[i] == ',')
            {
                i += 1;
            }
            let tok: String = chars[start..i].iter().collect();
            if is_iso_date(&tok, chars.get(i).copied()) {
                // Skip the rest of `2026-12-04`: the date is checked separately.
                while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '-') {
                    i += 1;
                }
            } else {
                out.push(tok.trim_end_matches(['.', ',']).to_string());
            }
        } else {
            i += 1;
        }
    }
    out
}

fn is_iso_date(tok: &str, next: Option<char>) -> bool {
    tok.len() == 4 && tok.chars().all(|c| c.is_ascii_digit()) && next == Some('-')
}

/// Spellings under which two documents may write the same number (`28.5`/`28,5`, `1,000`/`1.000`).
pub fn num_variants(tok: &str) -> HashSet<String> {
    let t = tok.trim_end_matches(['.', ',']);
    let dot = t.replace(',', ".");
    let no_comma = t.replace(',', "");
    let no_dot = t.replace('.', "");
    let thousands = no_dot.replace(',', ".");
    [t.to_string(), dot, no_comma, no_dot, thousands]
        .into_iter()
        .map(|v| {
            let v = v.trim_start_matches('0');
            if v.is_empty() { "0".into() } else { v.into() }
        })
        .collect()
}

/// Every spelling of every number in `text` (number words included when `with_words`).
pub fn number_set(text: &str, with_words: bool) -> HashSet<String> {
    let mut out: HashSet<String> = number_tokens(text)
        .iter()
        .flat_map(|t| num_variants(t))
        .collect();
    if with_words {
        for w in text
            .to_lowercase()
            .split(|c: char| !c.is_alphabetic())
            .filter(|w| !w.is_empty())
        {
            out.extend(num_word(w));
        }
    }
    out
}

/// Numbers of `text` that have no spelling in `allowed`.
pub fn unsupported_numbers(text: &str, allowed: &HashSet<String>) -> Vec<String> {
    number_tokens(text)
        .into_iter()
        .filter(|t| num_variants(t).is_disjoint(allowed))
        .collect()
}

// ---------------------------------------------------------------- fact sheet construction

#[derive(Deserialize)]
struct RawSheet {
    #[serde(default)]
    factual_headline: String,
    #[serde(default)]
    event_date: String,
    #[serde(default)]
    facts: Vec<RawFact>,
    #[serde(default)]
    quotes: Vec<RawQuote>,
}

#[derive(Deserialize)]
struct RawFact {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    subject: String,
    #[serde(default)]
    team: String,
    #[serde(default)]
    scope: String,
    #[serde(default)]
    evidence: String,
    #[serde(default)]
    attribution: Option<String>,
}

#[derive(Deserialize)]
struct RawQuote {
    #[serde(default)]
    speaker: String,
    #[serde(default)]
    original_text: String,
    #[serde(default)]
    translation: String,
}

fn snippet(s: &str) -> String {
    let t: String = s.chars().take(60).collect();
    if s.chars().count() > 60 {
        format!("{t}…")
    } else {
        t
    }
}

fn utc_date(t: Timestamp) -> Date {
    t.in_tz("UTC").map(|z| z.date()).unwrap_or_default()
}

/// Turns the model's answer into a checked fact sheet. A fact is dropped unless its evidence is a
/// literal span of the article and every number of its text is in the article (ADR 005); numbers
/// present in the article but not in the fact's own evidence are kept and flagged for the verifier.
pub fn build_sheet(answer: &Value, input: &Input) -> Result<Built> {
    let raw: RawSheet = serde_json::from_value(answer.clone())
        .context("the facts model answered with an unexpected JSON shape")?;
    let source = norm(input.text);
    let source_numbers = number_set(input.text, true);
    let mut dropped = Vec::new();
    let mut facts = Vec::new();

    for f in raw.facts {
        let what = snippet(&f.text);
        let mut drop = |reason: &str| {
            dropped.push(Dropped {
                what: what.clone(),
                reason: reason.to_string(),
            });
        };
        let evidence = norm_span(&f.evidence);
        let bad_numbers = unsupported_numbers(&f.text, &source_numbers);
        if f.text.trim().is_empty() {
            drop("empty text");
        } else if evidence.chars().count() < MIN_EVIDENCE_CHARS {
            drop("no evidence");
        } else if f.evidence.chars().count() > MAX_EVIDENCE_CHARS {
            drop("evidence too long");
        } else if f.evidence.to_lowercase().contains("split") {
            // "14 points on 45/50/90 shooting splits" is FG%/3P%/FT%: written as a plain ratio it reads as 45 of
            // 50 shots (story 568, 2026-12-18). Not worth the risk: the points and made threes stay as facts.
            drop("shooting splits are percentages, not makes/attempts");
        } else if !evidence_in(&source, &norm(&f.evidence)) {
            drop(&format!(
                "evidence is not a literal span of the article: «{}»",
                f.evidence.chars().take(160).collect::<String>()
            ));
        } else if !matches!(
            f.kind.as_str(),
            "datum" | "statement" | "rumour" | "context"
        ) {
            drop("unknown kind");
        } else if matches!(f.kind.as_str(), "statement" | "rumour")
            && f.attribution.as_deref().is_none_or(|a| a.trim().is_empty())
        {
            drop("statement or rumour without attribution");
        } else if !bad_numbers.is_empty() {
            drop(&format!(
                "numbers not in the article: {}",
                bad_numbers.join(", ")
            ));
        } else if facts.len() >= MAX_FACTS {
            drop("over the fact cap");
        } else {
            let own = number_set(&f.evidence, true);
            let outside = unsupported_numbers(&f.text, &own);
            facts.push(Fact {
                id: format!("f{}", facts.len() + 1),
                kind: f.kind,
                text: f.text.trim().to_string(),
                subject: f.subject.trim().to_string(),
                team: f.team.trim().to_string(),
                scope: if matches!(f.scope.as_str(), "game" | "season" | "career") {
                    f.scope
                } else {
                    "other".into()
                },
                origin: "S".into(),
                evidence: f.evidence.trim().to_string(),
                attribution: f
                    .attribution
                    .map(|a| a.trim().to_string())
                    .filter(|a| !a.is_empty()),
                source_url: input.url.to_string(),
                numbers_outside_evidence: outside,
                entity: None,
                date: None,
            });
        }
    }

    let mut quotes: Vec<Quote> = Vec::new();
    for q in raw.quotes {
        let span = norm_span(&q.original_text);
        let why = if span.chars().count() < MIN_EVIDENCE_CHARS {
            Some("quote too short")
        } else if !source.contains(&span) {
            Some("quote is not literal")
        } else if q.translation.trim().is_empty() {
            Some("quote without translation")
        } else if quotes.len() >= MAX_QUOTES {
            Some("over the quote cap")
        } else {
            None
        };
        match why {
            Some(reason) => dropped.push(Dropped {
                what: snippet(&q.original_text),
                reason: reason.into(),
            }),
            None => quotes.push(Quote {
                id: format!("q{}", quotes.len() + 1),
                speaker: q.speaker.trim().to_string(),
                original_text: q.original_text.trim().to_string(),
                translation: q.translation.trim().to_string(),
            }),
        }
    }

    Ok(Built {
        sheet: FactSheet {
            factual_headline: raw.factual_headline.trim().to_string(),
            event_date: plausible_date(&raw.event_date, input.published),
            facts,
            quotes,
        },
        dropped,
    })
}

/// Teams the source itself states for KB players, as `Name (Team)` (a box score line, a transactions list):
/// player card -> team card. Only an exact team name between the brackets counts ("(vs. Lakers)" does not), and a
/// player with two different teams in the text is left out.
pub fn stated_teams(text: &str, tagger: &Tagger) -> HashMap<usize, usize> {
    use crate::kb::Kind;
    let kb = &tagger.kb;
    let text = norm(text);
    let mut stated: HashMap<usize, Option<usize>> = HashMap::new();
    for (open, _) in text.match_indices(" (") {
        let inside = &text[open + 2..];
        let Some(inside) = inside.find(')').map(|end| &inside[..end]) else {
            continue;
        };
        let exact = |c: &crate::kb::Card| {
            std::iter::once(&c.name)
                .chain(&c.aliases)
                .chain(&c.nicknames)
                .chain(&c.official_name)
                .any(|n| norm(n) == inside)
        };
        let Some(team) = kb
            .cards
            .iter()
            .position(|c| c.kind == Kind::Team && exact(c))
        else {
            continue;
        };
        // The longest card name that ends right before the bracket ("Gary Trent Jr." over a shorter alias).
        let before = &text[..open];
        let player = kb
            .cards
            .iter()
            .enumerate()
            .filter(|(_, c)| c.kind == Kind::Player)
            .flat_map(|(i, c)| {
                std::iter::once(&c.name)
                    .chain(&c.aliases)
                    .map(move |n| (i, norm(n)))
            })
            .filter(|(_, n)| {
                before
                    .strip_suffix(n.as_str())
                    .is_some_and(|rest| !rest.ends_with(char::is_alphanumeric))
            })
            .max_by_key(|(_, n)| n.len());
        if let Some((player, _)) = player {
            stated
                .entry(player)
                .and_modify(|t| *t = t.filter(|&t| t == team))
                .or_insert(Some(team));
        }
    }
    stated
        .into_iter()
        .filter_map(|(p, t)| t.map(|t| (p, t)))
        .collect()
}

/// Players whose `plays_for` team in the KB on `day` is not the one the source states: the card is out of date.
/// Returns player card -> the KB teams that no longer hold.
pub fn outdated_teams(
    stated: &HashMap<usize, usize>,
    tagger: &Tagger,
    day: Date,
) -> BTreeMap<usize, Vec<usize>> {
    let kb = &tagger.kb;
    stated
        .iter()
        .filter_map(|(&player, team)| {
            let own: Vec<usize> = kb
                .own_relations_on(player, day)
                .into_iter()
                .filter(|(r, _)| r.kind == "plays_for")
                .filter_map(|(r, _)| kb.index_of(&r.target))
                .collect();
            (!own.is_empty() && !own.contains(team)).then_some((player, own))
        })
        .collect()
}

/// Removes the K facts that tie a player to a team the source contradicts ([`outdated_teams`]).
fn drop_outdated_k(k: &mut Vec<Fact>, outdated: &BTreeMap<usize, Vec<usize>>, tagger: &Tagger) {
    let cards = &tagger.kb.cards;
    k.retain(|f| {
        !outdated.iter().any(|(&p, teams)| {
            (f.subject == cards[p].name || f.text.contains(&cards[p].name))
                && teams.iter().any(|&t| f.text.contains(&cards[t].name))
        })
    });
}

/// The model's `event_date` if it is a real date close to the publication date, else `None`
/// (a wrong date is an invention; a missing one only costs a "recently").
/// Compares the `team` the facts model gave each fact with the KB: when the subject is a KB player with `plays_for`
/// relations on `day` and the named team is a KB team that is none of them, the model got the team wrong (story 514:
/// Cooper Flagg filed under the 76ers). One KB team: the field is corrected. Several: the fact is dropped, since
/// nothing says which one is meant. Subjects or teams the KB does not know are left alone. A team the source states for
/// the player (`stated`, [`stated_teams`]) wins over the KB, whose card may predate a trade. Returns what was fixed.
pub fn reconcile_teams(
    built: &mut Built,
    tagger: &Tagger,
    day: Date,
    stated: &HashMap<usize, usize>,
) -> Vec<String> {
    use crate::kb::Kind;
    let kb = &tagger.kb;
    let cards_of = |text: &str, kind: Kind| -> Vec<usize> {
        tagger
            .index
            .scan(kb, text, day)
            .mentions
            .iter()
            .map(|m| m.card)
            .filter(|&c| kb.cards[c].kind == kind)
            .collect()
    };
    let mut fixed = Vec::new();
    let mut kept = Vec::new();
    for mut f in std::mem::take(&mut built.sheet.facts) {
        let players = cards_of(&f.subject, Kind::Player);
        let named = cards_of(&f.team, Kind::Team);
        if let ([player], false) = (players.as_slice(), named.is_empty())
            && let Some(team) = stated.get(player)
        {
            if !named.contains(team) {
                let (who, team) = (&kb.cards[*player].name, kb.cards[*team].name.clone());
                fixed.push(format!("{who}: team «{}» -> {team} (source)", f.team));
                f.team = team;
            }
        } else if let ([player], false) = (players.as_slice(), named.is_empty()) {
            let own: Vec<usize> = kb
                .own_relations_on(*player, day)
                .into_iter()
                .filter(|(r, _)| r.kind == "plays_for")
                .filter_map(|(r, _)| kb.index_of(&r.target))
                .collect();
            if !own.is_empty() && !own.iter().any(|t| named.contains(t)) {
                let who = &kb.cards[*player].name;
                if let [only] = own.as_slice() {
                    let team = kb.cards[*only].name.clone();
                    fixed.push(format!("{who}: team «{}» -> {team} (KB)", f.team));
                    f.team = team;
                } else {
                    built.dropped.push(Dropped {
                        what: snippet(&f.text),
                        reason: format!("team «{}» contradicts the KB for {who}", f.team),
                    });
                    continue;
                }
            }
        }
        kept.push(f);
    }
    for (i, f) in kept.iter_mut().enumerate() {
        f.id = format!("f{}", i + 1);
    }
    built.sheet.facts = kept;
    fixed
}

/// Words that make a fact "X beat Y": with a score they turn it into a game result.
const RESULT_VERBS: [&str; 18] = [
    "venci",
    "gan",
    "derrot",
    "super",
    "impus",
    "cayer",
    "perdi",
    "beat",
    "defeat",
    "won ",
    "downed",
    "topped",
    "edged",
    "routed",
    "outlasted",
    "overcame",
    "lost",
    "fell ",
];

fn is_game_result(text: &str) -> bool {
    let t = text.to_lowercase();
    let score = t
        .as_bytes()
        .windows(3)
        .any(|w| w[0].is_ascii_digit() && w[1] == b'-' && w[2].is_ascii_digit())
        || t.contains('–');
    score && RESULT_VERBS.iter().any(|v| t.contains(v))
}

/// Drops a game-result fact between two KB teams when neither is the team of the players the sheet is about. The
/// facts model sometimes names as winner the team of a nearby sentence (story 628: "Los Sixers vencieron a los Bulls
/// por 128-107" in a story about Cooper Flagg, a Maverick). Evidence cannot tell these apart (the correct
/// "128-107 win" has the same shape), so the KB decides. Nothing is judged unless the sheet has KB players with a team on
/// `day`. Returns how many facts were dropped.
pub fn drop_foreign_results(built: &mut Built, tagger: &Tagger, day: Date) -> usize {
    use crate::kb::Kind;
    let kb = &tagger.kb;
    let scan = |text: &str, kind: Kind| -> Vec<usize> {
        let mut v: Vec<usize> = tagger
            .index
            .scan(kb, text, day)
            .mentions
            .iter()
            .map(|m| m.card)
            .filter(|&c| kb.cards[c].kind == kind)
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    };
    let mut story_teams: Vec<usize> = Vec::new();
    for f in built.sheet.facts.iter().filter(|f| f.origin == "S") {
        if let [player] = scan(&f.subject, Kind::Player).as_slice() {
            story_teams.extend(
                kb.own_relations_on(*player, day)
                    .into_iter()
                    .filter(|(r, _)| r.kind == "plays_for")
                    .filter_map(|(r, _)| kb.index_of(&r.target)),
            );
        }
    }
    if story_teams.is_empty() {
        return 0;
    }
    let before = built.sheet.facts.len();
    let mut kept = Vec::new();
    for f in std::mem::take(&mut built.sheet.facts) {
        let teams = if f.origin == "S" && is_game_result(&f.text) {
            scan(&f.text, Kind::Team)
        } else {
            Vec::new()
        };
        if teams.len() >= 2 && !teams.iter().any(|t| story_teams.contains(t)) {
            built.dropped.push(Dropped {
                what: snippet(&f.text),
                reason: "game result between teams that are not those of the story's players"
                    .into(),
            });
            continue;
        }
        kept.push(f);
    }
    for (i, f) in kept.iter_mut().enumerate() {
        f.id = format!("f{}", i + 1);
    }
    built.sheet.facts = kept;
    before - built.sheet.facts.len()
}

/// Final scores (ADR 038): puts the winner's points first and drops the results that contradict the stored box score.
/// Returns one note per change.
pub fn check_scores(
    built: &mut Built,
    finals: &[scores::Final],
    tagger: &Tagger,
    day: Date,
) -> Vec<String> {
    let mut notes = Vec::new();
    if let Some(t) = scores::winner_first(&built.sheet.factual_headline) {
        notes.push(format!("score order fixed in the headline: {t}"));
        built.sheet.factual_headline = t;
    }
    // The headline is not dropped: a draft that repeats its score fails the same check in `verify`.
    if let Some(why) = scores::contradiction(&built.sheet.factual_headline, day, finals, tagger) {
        notes.push(format!("the headline is wrong: {why}"));
    }
    let mut kept = Vec::new();
    for mut f in std::mem::take(&mut built.sheet.facts) {
        if f.origin == "S" {
            if let Some(t) = scores::winner_first(&f.text) {
                notes.push(format!("score order fixed: {t}"));
                f.text = t;
            }
            if let Some(why) = scores::contradiction(&f.text, day, finals, tagger) {
                notes.push(format!("result dropped: {why}"));
                built.dropped.push(Dropped {
                    what: snippet(&f.text),
                    reason: why,
                });
                continue;
            }
        }
        kept.push(f);
    }
    for (i, f) in kept.iter_mut().enumerate() {
        f.id = format!("f{}", i + 1);
    }
    built.sheet.facts = kept;
    notes
}

fn plausible_date(s: &str, published: Timestamp) -> Option<String> {
    let date: Date = s.trim().parse().ok()?;
    let at = date.at(12, 0, 0, 0).in_tz("UTC").ok()?.timestamp();
    let near = published - DATE_WINDOW_BEFORE..=published + DATE_WINDOW_AFTER;
    near.contains(&at).then(|| date.to_string())
}

// ---------------------------------------------------------------- run

#[allow(clippy::too_many_arguments)]
/// Builds the fact sheet of every approved article that has none yet (at most `limit` stories).
pub async fn run(
    cfg: &Config,
    area: &Area,
    db: &mut Db,
    ollama: &Llm,
    http: &Http,
    tagger: Option<&Tagger>,
    limit: Option<usize>,
    model_override: Option<&ModelSpec>,
) -> Result<()> {
    let mut todo = db.approved_articles(area.id())?;
    let total = todo.len();
    todo.truncate(limit.unwrap_or(usize::MAX));
    println!(
        "Facts: {} stories to process ({total} pending).",
        todo.len()
    );
    if todo.is_empty() {
        return Ok(());
    }
    let system = system_prompt(cfg, area)?;
    let schema = schema();
    let model = model_override.unwrap_or(&cfg.global.models.facts);
    for a in todo {
        match one(
            area,
            db,
            ollama,
            http,
            tagger,
            &cfg.global.kb,
            &system,
            &schema,
            model,
            &a,
        )
        .await
        {
            Ok(()) => {}
            Err(e) => {
                db.set_error(a.id, &format!("{e:#}"))?;
                println!(
                    "  [ERR] {} — {e:#} (stays {}, retried next run)",
                    a.title.trim(),
                    a.state
                );
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn one(
    area: &Area,
    db: &mut Db,
    ollama: &Llm,
    http: &Http,
    tagger: Option<&Tagger>,
    kb: &KbSettings,
    system: &str,
    schema: &Value,
    model: &ModelSpec,
    a: &Approved,
) -> Result<()> {
    let body = match &a.body {
        Some(b) => b.clone(),
        None => {
            let item = Item {
                source: a.source.clone(),
                language: a.language.clone(),
                url: a.url.clone(),
                title: a.title.clone(),
                summary: None,
                published_at: Some(a.when),
                body_selector: area
                    .sources
                    .iter()
                    .find(|s| s.name == a.source)
                    .and_then(|s| s.body_selector.clone()),
                body: None,
                game: None,
            };
            let ex = fetcher::fetch_body(http, &item).await?;
            let media_json = serde_json::to_string(&ex.media).unwrap_or_else(|_| "[]".to_string());
            db.save_body(a.id, &ex.text, &media_json)?;
            ex.text
        }
    };
    let text = cut_body(&body, MAX_BODY_CHARS);
    let input = Input {
        title: &a.title,
        source: &a.source,
        url: &a.url,
        published: a.when,
        text,
    };
    let entities = tagger
        .map(|t| t.entity_ids(&format!("{}\n{text}", a.title), utc_date(a.when)))
        .unwrap_or_default();

    let answer = ollama
        .chat_json(&ChatRequest {
            model,
            system,
            user: &user_prompt(&input),
            schema,
            temperature: 0.1,
            max_tokens: MAX_TOKENS,
        })
        .await?;
    let mut built = build_sheet(&answer.json, &input)?;
    if built.sheet.facts.is_empty() {
        bail!(
            "no fact survived the checks ({} dropped)",
            built.dropped.len()
        );
    }
    // K facts: what the KB knows about the entities on the story's date (ADR 015).
    let day = built
        .sheet
        .event_date
        .as_deref()
        .and_then(|d| d.parse().ok())
        .unwrap_or_else(|| utc_date(a.when));
    let stated = tagger.map(|t| stated_teams(text, t)).unwrap_or_default();
    let outdated = tagger
        .map(|t| outdated_teams(&stated, t, day))
        .unwrap_or_default();
    if let Some(t) = tagger {
        for &p in outdated.keys() {
            println!(
                "       KB outdated: {} plays for {} in the source; update the card",
                t.kb.cards[p].name, t.kb.cards[stated[&p]].name
            );
        }
        for note in reconcile_teams(&mut built, t, day, &stated) {
            println!("       team fixed: {note}");
        }
        let n = drop_foreign_results(&mut built, t, day);
        if n > 0 {
            println!("       {n} game result(s) dropped: teams are not the story's");
        }
        let finals = scores::finals(&db.area_games(area.id())?, t);
        for note in check_scores(&mut built, &finals, t, day) {
            println!("       {note}");
        }
        if built.sheet.facts.is_empty() {
            bail!("no fact survived the team and score checks");
        }
    }
    let k = tagger
        .map(|t| {
            let ctx = format!("{}\n{text}", a.title);
            let mut k = kfacts::k_facts(t, &ctx, day, kb, built.sheet.facts.len());
            drop_outdated_k(&mut k, &outdated, t);
            k
        })
        .unwrap_or_default();
    let k_count = k.len();
    built.sheet.facts.extend(k);
    let flagged = built
        .sheet
        .facts
        .iter()
        .filter(|f| !f.numbers_outside_evidence.is_empty())
        .count();
    db.save_fact_sheet(
        a.story_id,
        a.id,
        model.model_id(),
        &serde_json::to_string_pretty(&built.sheet)?,
        &serde_json::to_string(&entities)?,
        built.dropped.len(),
    )?;
    println!(
        "  [ok] {} — {} facts ({k_count} K), {} quotes, {} dropped, {flagged} flagged, {} entities, {:.0}s",
        a.title.trim(),
        built.sheet.facts.len(),
        built.sheet.quotes.len(),
        built.dropped.len(),
        entities.len(),
        answer.timings.seconds()
    );
    for d in &built.dropped {
        println!("       dropped: {} — {}", d.what, d.reason);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ARTICLE: &str = "Stephen Curry scored 28 points and the Warriors beat the Pelicans 112-108 on Monday.\n\n\
        “We played hard,” Curry said. The 1,000th game of his career is next week, according to ESPN.\n\n\
        Golden State is 14-9 this season.";

    fn input(text: &str) -> Input<'_> {
        Input {
            title: "Warriors beat Pelicans",
            source: "ESPN",
            url: "https://espn.test/a",
            published: "2026-12-08T10:00:00Z".parse().unwrap(),
            text,
        }
    }

    fn fact(text: &str, evidence: &str) -> Value {
        json!({"kind": "datum", "text": text, "subject": "Curry", "team": "Warriors",
               "scope": "game", "evidence": evidence})
    }

    fn sheet(facts: Vec<Value>, quotes: Vec<Value>, date: &str) -> Value {
        json!({"factual_headline": "h", "event_date": date, "facts": facts, "quotes": quotes})
    }

    #[test]
    fn literal_evidence_survives_and_ids_come_from_code() {
        let a = sheet(
            vec![
                fact("Curry anotó 28 puntos.", "Stephen Curry scored 28 points"),
                fact(
                    "Los Warriors ganaron 112-108.",
                    "beat the Pelicans 112-108 on Monday",
                ),
            ],
            vec![],
            "2026-12-07",
        );
        let built = build_sheet(&a, &input(ARTICLE)).unwrap();
        assert!(built.dropped.is_empty(), "{:?}", built.dropped);
        let ids: Vec<&str> = built.sheet.facts.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, ["f1", "f2"]);
        assert_eq!(built.sheet.facts[0].origin, "S");
        assert_eq!(built.sheet.facts[0].source_url, "https://espn.test/a");
        assert_eq!(built.sheet.event_date.as_deref(), Some("2026-12-07"));
    }

    #[test]
    fn elided_evidence_is_accepted_only_when_every_part_is_literal_and_close() {
        let src = norm(ARTICLE);
        let ok = |e: &str| evidence_in(&src, &norm(e));
        assert!(ok(
            "Stephen Curry scored 28 points ... beat the Pelicans 112-108"
        ));
        assert!(ok(
            "Stephen Curry scored 28 points … beat the Pelicans 112-108"
        ));
        assert!(!ok(
            "Stephen Curry scored 30 points ... beat the Pelicans 112-108"
        ));
        // out of order
        assert!(!ok(
            "beat the Pelicans 112-108 ... Stephen Curry scored 28 points"
        ));
        // too far apart
        let far = format!("Start of it here.{}End of it here.", " filler".repeat(100));
        assert!(!evidence_in(
            &norm(&far),
            &norm("Start of it here. ... End of it here.")
        ));
        // a fragment too short to prove anything
        assert!(!ok("Stephen Curry scored 28 points ... ok"));
    }

    #[test]
    fn evidence_must_be_literal_and_numbers_must_exist() {
        let a = sheet(
            vec![
                // Paraphrased evidence.
                fact("Curry anotó 28 puntos.", "Curry had 28 points"),
                // Literal evidence but a number that is not in the article.
                fact("Curry anotó 30 puntos.", "Stephen Curry scored 28 points"),
                // Number written the other way (28.5 / 28,5) is fine; here 1.000 = 1,000.
                fact(
                    "Su partido número 1.000 es la próxima semana.",
                    "The 1,000th game of his career is next week",
                ),
                // Too short to prove anything.
                fact("Algo.", "he"),
            ],
            vec![],
            "",
        );
        let built = build_sheet(&a, &input(ARTICLE)).unwrap();
        let kept: Vec<&str> = built.sheet.facts.iter().map(|f| f.text.as_str()).collect();
        assert_eq!(kept, ["Su partido número 1.000 es la próxima semana."]);
        let reasons: Vec<&str> = built.dropped.iter().map(|d| d.reason.as_str()).collect();
        assert!(reasons[0].contains("literal span"), "{reasons:?}");
        assert!(
            reasons[1].contains("numbers not in the article: 30"),
            "{reasons:?}"
        );
        assert!(reasons[2].contains("no evidence"), "{reasons:?}");
    }

    #[test]
    fn number_in_the_article_but_outside_own_evidence_is_flagged() {
        // 14 is in the article ("14-9") but not in the evidence the fact cites.
        let a = sheet(
            vec![fact(
                "Curry anotó 28 puntos y los Warriors tienen 14 victorias.",
                "Stephen Curry scored 28 points",
            )],
            vec![],
            "",
        );
        let built = build_sheet(&a, &input(ARTICLE)).unwrap();
        assert_eq!(built.sheet.facts.len(), 1);
        assert_eq!(built.sheet.facts[0].numbers_outside_evidence, ["14"]);
    }

    #[test]
    fn statements_and_rumours_need_attribution() {
        let mut rumour = fact(
            "Curry llegará a 1.000 partidos.",
            "The 1,000th game of his career is next week",
        );
        rumour["kind"] = json!("rumour");
        let mut attributed = rumour.clone();
        attributed["attribution"] = json!("ESPN");
        let built = build_sheet(
            &sheet(vec![rumour, attributed], vec![], ""),
            &input(ARTICLE),
        )
        .unwrap();
        assert_eq!(built.sheet.facts.len(), 1);
        assert_eq!(built.sheet.facts[0].attribution.as_deref(), Some("ESPN"));
        assert!(built.dropped[0].reason.contains("without attribution"));
    }

    #[test]
    fn quotes_must_be_literal() {
        let quotes = vec![
            json!({"speaker": "Curry", "original_text": "We played hard", "translation": "Jugamos duro"}),
            json!({"speaker": "Curry", "original_text": "We played great", "translation": "Jugamos genial"}),
        ];
        let built = build_sheet(&sheet(vec![], quotes, ""), &input(ARTICLE)).unwrap();
        assert_eq!(built.sheet.quotes.len(), 1);
        assert_eq!(built.sheet.quotes[0].id, "q1");
        assert_eq!(built.dropped.len(), 1);
        assert!(built.dropped[0].reason.contains("not literal"));
    }

    #[test]
    fn event_date_must_be_close_to_publication() {
        let p: Timestamp = "2026-12-08T10:00:00Z".parse().unwrap();
        assert_eq!(
            plausible_date("2026-12-07", p).as_deref(),
            Some("2026-12-07")
        );
        assert_eq!(
            plausible_date("2026-12-01", p).as_deref(),
            Some("2026-12-01")
        );
        assert!(plausible_date("2026-12-11", p).is_some(), "72 h ahead");
        assert_eq!(plausible_date("2026-12-12", p), None, "too far ahead");
        assert_eq!(plausible_date("2026-11-20", p), None, "too old");
        assert_eq!(plausible_date("2027-01-01", p), None, "in the future");
        assert_eq!(plausible_date("2026-02-30", p), None, "not a date");
        assert_eq!(plausible_date("", p), None);
    }

    #[test]
    fn numbers_ignore_dates_and_accept_other_spellings() {
        assert_eq!(
            number_tokens("112-108 on 2026-12-04, 28.5%"),
            ["112", "108", "28.5"]
        );
        let article = number_set("He scored 28.5 and 1,000 and two blocks", true);
        assert!(unsupported_numbers("28,5 puntos, 1.000 y 2 tapones", &article).is_empty());
        assert_eq!(unsupported_numbers("29 puntos", &article), ["29"]);
    }

    #[test]
    fn norm_ignores_quote_style_case_and_whitespace() {
        assert_eq!(
            norm_span("“We  played\nhard,”"),
            norm_span("we played hard")
        );
        assert_eq!(norm("A–B"), "a-b");
    }

    #[test]
    fn body_is_cut_at_a_paragraph() {
        let text = "aaaa aaaa\n\nbbbb bbbb\n\ncccc cccc";
        assert_eq!(cut_body(text, 100), text);
        assert_eq!(cut_body(text, 25), "aaaa aaaa\n\nbbbb bbbb");
        assert_eq!(cut_body("abcdefghij", 4), "abcd");
    }

    #[test]
    fn schema_has_no_ids_and_enums() {
        let s = schema();
        assert!(
            s["properties"]["facts"]["items"]["properties"]
                .get("id")
                .is_none()
        );
        assert_eq!(s["properties"]["facts"]["maxItems"], MAX_FACTS);
    }

    #[test]
    fn shooting_splits_are_dropped() {
        let article =
            "He scored 14 points on 45/50/90 shooting splits and nailed 4 out of his 8 threes.";
        let a = sheet(
            vec![
                fact(
                    "Klay Thompson anotó 14 puntos con una efectividad de 45/50.",
                    "He scored 14 points on 45/50/90 shooting splits",
                ),
                fact(
                    "Klay Thompson encestó 4 de sus 8 triples.",
                    "nailed 4 out of his 8 threes",
                ),
            ],
            vec![],
            "",
        );
        let built = build_sheet(&a, &input(article)).unwrap();
        let kept: Vec<&str> = built.sheet.facts.iter().map(|f| f.text.as_str()).collect();
        assert_eq!(kept, ["Klay Thompson encestó 4 de sus 8 triples."]);
        assert!(built.dropped[0].reason.contains("splits"));
    }

    #[test]
    fn team_of_a_player_follows_the_kb() {
        use crate::kb::{Kb, RelationKind, parse_card};
        use std::collections::BTreeMap;
        use std::path::Path;
        let card = |id: &str, kind: &str, name: &str, extra: &str| {
            parse_card(
                &format!("+++\nid = \"{id}\"\nkind = \"{kind}\"\nname = \"{name}\"\nupdated = 2026-12-08\n{extra}+++\n"),
                Path::new("c.md"),
            )
            .unwrap()
        };
        let plays = |t: &str| format!("[[relations]]\nkind = \"plays_for\"\ntarget = \"{t}\"\n");
        let cards = vec![
            card(
                "dallas-mavericks",
                "team",
                "Dallas Mavericks",
                "nicknames = [\"Mavericks\"]\n",
            ),
            card(
                "philadelphia-76ers",
                "team",
                "Philadelphia 76ers",
                "nicknames = [\"76ers\"]\n",
            ),
            card(
                "miami-heat",
                "team",
                "Miami Heat",
                "nicknames = [\"Heat\"]\n",
            ),
            card(
                "cooper-flagg",
                "player",
                "Cooper Flagg",
                &plays("dallas-mavericks"),
            ),
            card(
                "two-way",
                "player",
                "Two Way",
                &format!("{}{}", plays("dallas-mavericks"), plays("miami-heat")),
            ),
        ];
        let kinds = BTreeMap::from([("plays_for".to_string(), RelationKind::default())]);
        let tagger = Tagger::new(Kb::from_cards(cards, kinds)).unwrap();
        let text =
            "Cooper Flagg scored 20 points. Two Way added 8 points. Mystery Guy had 5 points.";
        let fact = |t: &str, subject: &str, team: &str| {
            json!({"kind": "datum", "text": t, "subject": subject, "team": team, "scope": "game",
                   "evidence": t})
        };
        let mut built = build_sheet(
            &sheet(
                vec![
                    fact("Cooper Flagg scored 20 points", "Cooper Flagg", "76ers"),
                    fact("Two Way added 8 points", "Two Way", "76ers"),
                    fact("Mystery Guy had 5 points", "Mystery Guy", "76ers"),
                ],
                vec![],
                "2026-12-18",
            ),
            &input(text),
        )
        .unwrap();
        let fixed = reconcile_teams(
            &mut built,
            &tagger,
            "2026-12-18".parse().unwrap(),
            &HashMap::new(),
        );
        assert_eq!(fixed.len(), 1, "{fixed:?}");
        let facts = &built.sheet.facts;
        assert_eq!(facts.len(), 2, "{facts:?}");
        assert_eq!(facts[0].team, "Dallas Mavericks");
        assert_eq!(facts[1].subject, "Mystery Guy");
        assert_eq!(facts[1].team, "76ers");
        assert_eq!(facts[1].id, "f2");
        assert!(built.dropped[0].reason.contains("contradicts the KB"));
    }

    /// Incident 2026-12-23 (story 739): the card was older than the trade and overwrote the box score's team.
    #[test]
    fn a_team_stated_by_the_source_wins_over_an_outdated_card() {
        use crate::kb::{Kb, RelationKind, parse_card};
        use std::path::Path;
        let card = |id: &str, kind: &str, name: &str, extra: &str| {
            parse_card(
                &format!("+++\nid = \"{id}\"\nkind = \"{kind}\"\nname = \"{name}\"\nupdated = 2026-12-08\n{extra}+++\n"),
                Path::new("c.md"),
            )
            .unwrap()
        };
        let clippers = "[[relations]]\nkind = \"plays_for\"\ntarget = \"clippers\"\n";
        let cards = vec![
            card(
                "nuggets",
                "team",
                "Denver Nuggets",
                "nicknames = [\"Nuggets\"]\n",
            ),
            card(
                "clippers",
                "team",
                "Los Angeles Clippers",
                "aliases = [\"LA Clippers\"]\n",
            ),
            card("rui-hachimura", "player", "Rui Hachimura", clippers),
            card("kris-dunn", "player", "Kris Dunn", clippers),
        ];
        let kinds = BTreeMap::from([("plays_for".to_string(), RelationKind::default())]);
        let tagger = Tagger::new(Kb::from_cards(cards, kinds)).unwrap();
        let day: Date = "2026-12-23".parse().unwrap();
        let text = "Rui Hachimura (Denver Nuggets): 23 points. Kris Dunn (vs. Denver Nuggets) had 8 points.";
        let stated = stated_teams(text, &tagger);
        assert_eq!(stated, HashMap::from([(2, 0)]), "only an exact team counts");
        // A player with two teams in the text is not decided by the source.
        let both = "Rui Hachimura (Nuggets) scored. Rui Hachimura (LA Clippers) scored.";
        assert!(stated_teams(both, &tagger).is_empty());

        let fact = |t: &str, subject: &str, team: &str| {
            json!({"kind": "datum", "text": t, "subject": subject, "team": team, "scope": "game",
                   "evidence": t})
        };
        for (model_team, notes) in [("Denver Nuggets", 0), ("LA Clippers", 1)] {
            let line = "Rui Hachimura (Denver Nuggets): 23 points";
            let raw = sheet(
                vec![fact(line, "Rui Hachimura", model_team)],
                vec![],
                "2026-12-23",
            );
            let mut built = build_sheet(&raw, &input(text)).unwrap();
            let fixed = reconcile_teams(&mut built, &tagger, day, &stated);
            assert_eq!(fixed.len(), notes, "{fixed:?}");
            assert_eq!(built.sheet.facts[0].team, "Denver Nuggets");
        }

        // The card's stale membership does not come back as a K fact; the other player's stays.
        let settings = KbSettings {
            max_cards_per_story: 10,
            max_k_chars: 2000,
        };
        let outdated = outdated_teams(&stated, &tagger, day);
        let mut k = kfacts::k_facts(&tagger, text, day, &settings, 1);
        drop_outdated_k(&mut k, &outdated, &tagger);
        assert!(k.iter().all(|f| !f.text.contains("Hachimura")), "{k:?}");
        assert!(k.iter().any(|f| f.text.contains("Kris Dunn")), "{k:?}");
    }

    #[test]
    fn a_result_between_foreign_teams_is_dropped() {
        use crate::kb::{Kb, RelationKind, parse_card};
        use std::collections::BTreeMap;
        use std::path::Path;
        let card = |id: &str, kind: &str, name: &str, extra: &str| {
            parse_card(
                &format!("+++\nid = \"{id}\"\nkind = \"{kind}\"\nname = \"{name}\"\nupdated = 2026-12-08\n{extra}+++\n"),
                Path::new("c.md"),
            )
            .unwrap()
        };
        let nick = |n: &str| format!("nicknames = [\"{n}\"]\n");
        let cards = vec![
            card(
                "dallas-mavericks",
                "team",
                "Dallas Mavericks",
                &nick("Mavericks"),
            ),
            card(
                "philadelphia-76ers",
                "team",
                "Philadelphia 76ers",
                &nick("Sixers"),
            ),
            card("chicago-bulls", "team", "Chicago Bulls", &nick("Bulls")),
            card(
                "cooper-flagg",
                "player",
                "Cooper Flagg",
                "[[relations]]\nkind = \"plays_for\"\ntarget = \"dallas-mavericks\"\n",
            ),
        ];
        let kinds = BTreeMap::from([("plays_for".to_string(), RelationKind::default())]);
        let tagger = Tagger::new(Kb::from_cards(cards, kinds)).unwrap();
        let text = "Cooper Flagg scored 48 points. Los Sixers vencieron a los Bulls por 128-107. Los Mavericks vencieron a los Bulls 128-107.";
        let fact = |t: &str, subject: &str| json!({"kind": "datum", "text": t, "subject": subject, "team": "", "scope": "game", "evidence": t});
        let day: Date = "2026-12-21".parse().unwrap();
        let facts = |list: Vec<Value>| {
            build_sheet(&sheet(list, vec![], "2026-12-21"), &input(text)).unwrap()
        };
        let mut built = facts(vec![
            fact("Cooper Flagg scored 48 points", "Cooper Flagg"),
            fact("Los Sixers vencieron a los Bulls por 128-107", "Sixers"),
            fact("Los Mavericks vencieron a los Bulls 128-107", "Mavericks"),
        ]);
        assert_eq!(drop_foreign_results(&mut built, &tagger, day), 1);
        let kept: Vec<&str> = built
            .sheet
            .facts
            .iter()
            .map(|f| f.subject.as_str())
            .collect();
        assert_eq!(kept, ["Cooper Flagg", "Mavericks"]);
        assert_eq!(built.sheet.facts[1].id, "f2");
        // Without a KB player on the sheet nothing can be judged.
        let mut built = facts(vec![fact(
            "Los Sixers vencieron a los Bulls por 128-107",
            "Sixers",
        )]);
        assert_eq!(drop_foreign_results(&mut built, &tagger, day), 0);

        // Final scores (ADR 038): order fixed, a result against the box score dropped, ids renumbered.
        let text = "Los Sixers vencieron a los Bulls por 118-107. Los Mavericks ganaron 101-120. Flagg jugó 30 minutos.";
        let mut built = build_sheet(
            &sheet(
                vec![
                    fact("Los Sixers vencieron a los Bulls por 118-107", "Sixers"),
                    fact("Los Mavericks ganaron 101-120", "Mavericks"),
                ],
                vec![],
                "2026-12-21",
            ),
            &input(text),
        )
        .unwrap();
        let game = r#"{"espn_game_id":"1","date":"2026-12-20","start_time_utc":"x","arena":null,"city":null,
            "status":"final","home":{"name":"Philadelphia 76ers","abbr":null,"score":128},
            "away":{"name":"Chicago Bulls","abbr":null,"score":107}}"#;
        let finals = scores::finals(&[game.to_string()], &tagger);
        assert_eq!(check_scores(&mut built, &finals, &tagger, day).len(), 2);
        assert_eq!(built.sheet.facts.len(), 1);
        assert_eq!(built.sheet.facts[0].id, "f1");
        assert_eq!(built.sheet.facts[0].text, "Los Mavericks ganaron 120-101");
    }
}
