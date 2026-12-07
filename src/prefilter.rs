//! Deterministic prefilter (pipeline step 3, docs/PLAN.md §1, ADR 008).
//! Runs before any LLM call so the editor only sees plausible candidates. Per-source volume is
//! already capped at fetch time by `max_items`.

use crate::config::Prefilter;
use crate::dedup::fold;
use jiff::{SignedDuration, Timestamp};

/// Why an item was dropped. `None` from [`check`] means it passes.
#[derive(Debug, PartialEq, Eq)]
pub enum Reject {
    TooOld,
    Excluded(String),
    NoIncludeWord,
}

impl std::fmt::Display for Reject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Reject::TooOld => write!(f, "older than max_age_hours"),
            Reject::Excluded(w) => write!(f, "exclude word \"{w}\""),
            Reject::NoIncludeWord => write!(f, "no include word"),
        }
    }
}

/// Checks one item. Words match whole words (or whole phrases), case- and accent-insensitive,
/// in the title and summary. `when` is the publication date (or the fetch date if unknown).
pub fn check(
    rules: &Prefilter,
    max_age_hours: u32,
    now: Timestamp,
    title: &str,
    summary: Option<&str>,
    when: Timestamp,
) -> Option<Reject> {
    if now.duration_since(when) > SignedDuration::from_hours(i64::from(max_age_hours)) {
        return Some(Reject::TooOld);
    }
    let text = words(&format!("{title} {}", summary.unwrap_or_default()));
    if let Some(w) = rules.exclude_words.iter().find(|w| contains(&text, w)) {
        return Some(Reject::Excluded(w.clone()));
    }
    if !rules.include_words.is_empty() && !rules.include_words.iter().any(|w| contains(&text, w)) {
        return Some(Reject::NoIncludeWord);
    }
    None
}

/// Folded text as ` w1 w2 … ` so a phrase can be matched with surrounding spaces.
fn words(s: &str) -> String {
    let joined = fold(s)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    format!(" {joined} ")
}

fn contains(text: &str, word: &str) -> bool {
    let w = words(word);
    !w.trim().is_empty() && text.contains(&w)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(include: &[&str], exclude: &[&str]) -> Prefilter {
        Prefilter {
            include_words: include.iter().map(|s| s.to_string()).collect(),
            exclude_words: exclude.iter().map(|s| s.to_string()).collect(),
        }
    }

    const NOW: &str = "2026-12-07T12:00:00Z";

    fn run(r: &Prefilter, title: &str, summary: Option<&str>, when: &str) -> Option<Reject> {
        check(
            r,
            36,
            NOW.parse().unwrap(),
            title,
            summary,
            when.parse().unwrap(),
        )
    }

    #[test]
    fn exclude_words_match_whole_words_without_case_or_accents() {
        let r = rules(&[], &["betting", "apuestas", "player props"]);
        assert_eq!(
            run(&r, "Best BETTING picks tonight", None, NOW),
            Some(Reject::Excluded("betting".into()))
        );
        assert!(run(&r, "Las Apuestas del día", None, NOW).is_some());
        assert!(run(&r, "Lakers win", Some("Top player-props for Sunday"), NOW).is_some());
        // Substrings of other words do not count.
        assert_eq!(run(&r, "Abetting the comeback", None, NOW), None);
    }

    #[test]
    fn include_words_are_required_when_present() {
        let r = rules(&["Lakers"], &[]);
        assert_eq!(
            run(&r, "Celtics beat Heat", None, NOW),
            Some(Reject::NoIncludeWord)
        );
        assert_eq!(run(&r, "Los lakers ganan", None, NOW), None);
    }

    #[test]
    fn old_items_are_dropped() {
        let r = rules(&[], &[]);
        assert_eq!(run(&r, "x", None, "2026-12-06T00:01:00Z"), None);
        assert_eq!(
            run(&r, "x", None, "2026-12-05T23:59:00Z"),
            Some(Reject::TooOld)
        );
    }
}
