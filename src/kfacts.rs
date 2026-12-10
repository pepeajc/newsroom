//! K facts (Phase 6 step 2, ADR 015): KB knowledge about the entities of a story, turned into fact-sheet
//! facts with `origin: "K"`. Deterministic, no LLM. Only what was true on the story's date is used, and
//! the whole set stays inside `[kb]` budgets (`max_cards_per_story`, `max_k_chars`).

use crate::config::KbSettings;
use crate::facts::{Fact, MAX_EVIDENCE_CHARS};
use crate::kb::{Kb, Tagger, parse_partial_date};
use jiff::civil::Date;
use std::collections::HashSet;

/// K facts for the entities `text` mentions on `date`, ids continuing after `first_id` S facts.
///
/// Priority: relation paths between mentioned entities (who coaches whom, who is a teammate), then each
/// card's own current relations, then its dated bullets. Cards are the most mentioned first.
pub fn k_facts(
    tagger: &Tagger,
    text: &str,
    date: Date,
    settings: &KbSettings,
    first_id: usize,
) -> Vec<Fact> {
    let kb = &tagger.kb;
    let mut mentions = tagger.index.scan(kb, text, date).mentions;
    mentions.sort_by_key(|m| (std::cmp::Reverse(m.count), m.via_context, m.card));
    mentions.truncate(settings.max_cards_per_story);
    let cards: Vec<usize> = mentions.iter().map(|m| m.card).collect();

    let mut out = Builder {
        facts: Vec::new(),
        seen: HashSet::new(),
        chars: 0,
        max_chars: settings.max_k_chars,
        first_id,
    };

    // A pair already stated by a card's own relation is not repeated as a 1-edge path (it would
    // come out as the same fact read from the other side: "T has player P" / "P plays for T").
    let own_pairs: HashSet<(usize, usize)> = cards
        .iter()
        .flat_map(|&c| {
            kb.own_relations_on(c, date)
                .into_iter()
                .filter_map(move |(r, _)| kb.index_of(&r.target).map(|t| (c.min(t), c.max(t))))
        })
        .collect();

    // 1. Paths between mentioned entities.
    for path in kb.paths(&cards, date) {
        if let [e] = path.as_slice()
            && own_pairs.contains(&(e.from.min(e.to), e.from.max(e.to)))
        {
            continue;
        }
        let text = path
            .iter()
            .map(|e| edge_text(kb, e.from, &e.kind, e.to))
            .collect::<Vec<_>>()
            .join("; ");
        let evidence = format!("{} ({date})", kb.describe_path(&path));
        let origin = kb.cards[path[0].from].id.clone();
        let subject = kb.cards[path[0].from].name.clone();
        if !out.push(
            text,
            &subject,
            "other",
            evidence,
            origin,
            Some(date.to_string()),
        ) {
            return out.facts;
        }
    }

    // 2. Each card's own relations valid on the date, 3. its dated bullets.
    for &c in &cards {
        let card = &kb.cards[c];
        for (r, _) in kb.own_relations_on(c, date) {
            let Some(t) = kb.index_of(&r.target) else {
                continue;
            };
            let mut text = edge_text(kb, c, &r.kind, t);
            if let Some(since) = &r.since {
                text.push_str(&format!(" (since {since})"));
            }
            let evidence = format!(
                "{}: {} -> {}{}",
                card.id,
                r.kind,
                r.target,
                span_text(r.since.as_deref(), r.until.as_deref())
            );
            if !out.push(
                text,
                &card.name,
                "other",
                evidence,
                card.id.clone(),
                Some(date.to_string()),
            ) {
                return out.facts;
            }
        }
        for b in bullets(&card.body) {
            // A card edited after the story may know things that had not happened yet.
            if b.date > date {
                continue;
            }
            if !out.push(
                format!("({}) {}", b.date_text, b.text),
                &card.name,
                "career",
                b.line,
                card.id.clone(),
                Some(b.date_text),
            ) {
                return out.facts;
            }
        }
    }
    out.facts
}

struct Builder {
    facts: Vec<Fact>,
    seen: HashSet<String>,
    chars: usize,
    max_chars: usize,
    first_id: usize,
}

impl Builder {
    /// Adds a fact; `false` when the character budget is spent (stop adding).
    fn push(
        &mut self,
        text: String,
        subject: &str,
        scope: &str,
        evidence: String,
        entity: String,
        date: Option<String>,
    ) -> bool {
        if !self.seen.insert(text.clone()) {
            return true;
        }
        if self.chars + text.chars().count() > self.max_chars {
            return false;
        }
        self.chars += text.chars().count();
        self.facts.push(Fact {
            id: format!("k{}", self.first_id + self.facts.len() + 1),
            kind: "datum".into(),
            text,
            subject: subject.to_string(),
            team: String::new(),
            scope: scope.into(),
            origin: "K".into(),
            evidence: evidence.chars().take(MAX_EVIDENCE_CHARS).collect(),
            attribution: None,
            source_url: format!("kb:{entity}"),
            numbers_outside_evidence: Vec::new(),
            entity: Some(entity),
            date,
        });
        true
    }
}

fn edge_text(kb: &Kb, from: usize, kind: &str, to: usize) -> String {
    format!(
        "{} {} {}",
        kb.cards[from].name,
        kind.replace('_', " "),
        kb.cards[to].name
    )
}

fn span_text(since: Option<&str>, until: Option<&str>) -> String {
    match (since, until) {
        (Some(s), Some(u)) => format!(" [{s}, {u})"),
        (Some(s), None) => format!(" [since {s}]"),
        (None, Some(u)) => format!(" [until {u}]"),
        (None, None) => String::new(),
    }
}

/// A `- (date) text [source: …]` line of a card.
struct Bullet {
    date: Date,
    date_text: String,
    text: String,
    /// The whole line, source included: it is the fact's evidence.
    line: String,
}

fn bullets(body: &str) -> Vec<Bullet> {
    body.lines()
        .filter_map(|l| {
            let l = l.trim();
            let rest = l.strip_prefix("- ").or_else(|| l.strip_prefix("* "))?;
            let rest = rest.strip_prefix('(')?;
            let (date_text, rest) = rest.split_once(')')?;
            let date = parse_partial_date(date_text.trim()).ok()?;
            let text = rest.split("[source:").next()?.trim();
            (!text.is_empty()).then(|| Bullet {
                date,
                date_text: date_text.trim().to_string(),
                text: text.to_string(),
                line: l.to_string(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    fn tagger() -> Tagger {
        Tagger::new(
            Kb::load_from(
                Path::new("kb/relations.toml"),
                &[PathBuf::from("tests/fixtures/kb/demo")],
            )
            .unwrap(),
        )
        .unwrap()
    }

    fn settings(cards: usize, chars: usize) -> KbSettings {
        KbSettings {
            max_cards_per_story: cards,
            max_k_chars: chars,
        }
    }

    fn day(s: &str) -> Date {
        s.parse().unwrap()
    }

    const TEXT: &str = "Demo Guard and Demo Forward lead the Lakers, coached by Demo Coach.";

    #[test]
    fn relations_and_bullets_become_k_facts_with_ids_after_s() {
        let t = tagger();
        let facts = k_facts(&t, TEXT, day("2026-12-01"), &settings(8, 6000), 3);
        assert!(!facts.is_empty());
        assert!(facts.iter().all(|f| f.origin == "K" && f.entity.is_some()));
        assert_eq!(facts[0].id, "k4");
        let texts: Vec<&str> = facts.iter().map(|f| f.text.as_str()).collect();
        assert!(texts.iter().any(|t| t.contains("Demo Guard plays for")));
        assert!(
            texts
                .iter()
                .any(|t| t.starts_with("(2021-06) Selected 10th overall"))
        );
        let bullet = facts
            .iter()
            .find(|f| f.text.contains("Selected 10th"))
            .unwrap();
        assert!(bullet.evidence.contains("[source: test fixture]"));
        assert_eq!(bullet.source_url, "kb:demo-guard");
    }

    #[test]
    fn a_relation_is_not_stated_twice_from_both_sides() {
        let t = tagger();
        let facts = k_facts(
            &t,
            "Demo Guard and the Lakers",
            day("2026-12-01"),
            &settings(8, 6000),
            0,
        );
        let both = facts
            .iter()
            .filter(|f| {
                f.text.contains("Demo Guard")
                    && f.text.contains("Lakers")
                    && !f.text.starts_with('(')
            })
            .count();
        assert_eq!(both, 1, "{facts:#?}");
    }

    #[test]
    fn only_relations_valid_on_the_date() {
        let t = tagger();
        let before = k_facts(
            &t,
            "Demo Guard and the Clippers",
            day("2024-12-01"),
            &settings(8, 6000),
            0,
        );
        let texts: Vec<&str> = before.iter().map(|f| f.text.as_str()).collect();
        assert!(
            texts
                .iter()
                .any(|t| t.contains("played for Los Angeles Clippers"))
        );
        assert!(
            !texts
                .iter()
                .any(|t| t.contains("plays for Los Angeles Lakers"))
        );
    }

    #[test]
    fn bullets_dated_after_the_story_are_left_out() {
        let t = tagger();
        let facts = k_facts(&t, "Demo Guard", day("2021-01-01"), &settings(8, 6000), 0);
        assert!(!facts.iter().any(|f| f.text.contains("Selected 10th")));
    }

    #[test]
    fn budgets_limit_cards_and_characters() {
        let t = tagger();
        let one_card = k_facts(&t, TEXT, day("2026-12-01"), &settings(1, 6000), 0);
        let all = k_facts(&t, TEXT, day("2026-12-01"), &settings(8, 6000), 0);
        assert!(one_card.len() < all.len());
        let tiny = k_facts(&t, TEXT, day("2026-12-01"), &settings(8, 60), 0);
        let total: usize = tiny.iter().map(|f| f.text.chars().count()).sum();
        assert!(total <= 60);
    }

    #[test]
    fn bullet_parsing() {
        let b = bullets(
            "## Facts\n- (2024-05) Won it. [source: x]\n- no date. [source: y]\n- (soon) bad. [source: z]\n",
        );
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].text, "Won it.");
        assert_eq!(b[0].date_text, "2024-05");
    }
}
