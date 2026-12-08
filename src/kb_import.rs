//! `kb import`: create KB cards from a JSON file of records (ADR 011). Area-agnostic.
//!
//! Rules: existing cards (same id or same Wikidata item) are never touched, only diffed; a plain
//! alias shared with any other card becomes ambiguous; a term equal to another card's name is
//! dropped (names are never ambiguous); existing cards that hold a newly shared term as a plain
//! alias are listed for a human to mark it ambiguous. Every created card is re-validated.

use crate::kb::{self, Card, Kb, Kind, Relation};
use anyhow::{Context, Result, bail};
use jiff::civil::Date;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

/// One card to create, as written by an import script.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub id: String,
    pub kind: Kind,
    pub name: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub nicknames: Vec<String>,
    #[serde(default)]
    pub ambiguous_aliases: Vec<String>,
    pub wikidata: Option<String>,
    pub position: Option<String>,
    pub nationality: Option<String>,
    pub birth_date: Option<String>,
    #[serde(default)]
    pub relations: Vec<Relation>,
    /// Fact bullets without the leading "- "; each needs a `[source: …]`.
    #[serde(default)]
    pub facts: Vec<String>,
    /// Notes for the human reviewer; not written to the card.
    #[serde(default)]
    pub review: Vec<String>,
}

/// What an import would do. Built without touching the disk.
#[derive(Debug, Default)]
pub struct Plan {
    /// Records to write (terms already adjusted) and the adjustments made.
    pub create: Vec<(Record, Vec<String>)>,
    /// Record id, matching card id, differences (empty = same).
    pub existing: Vec<(String, String, Vec<String>)>,
    /// Record id and reason.
    pub skipped: Vec<(String, String)>,
    /// Existing card id → terms it must list in `ambiguous_aliases`.
    pub mark_ambiguous: BTreeMap<String, BTreeSet<String>>,
}

pub fn read_records(file: &Path) -> Result<Vec<Record>> {
    let text =
        fs::read_to_string(file).with_context(|| format!("cannot read {}", file.display()))?;
    serde_json::from_str(&text).with_context(|| format!("invalid import file {}", file.display()))
}

fn record_problem(r: &Record) -> Option<String> {
    if !kb::is_slug(&r.id) {
        return Some("id must be lowercase ASCII words joined by '-'".into());
    }
    if r.name.trim().is_empty() {
        return Some("empty name".into());
    }
    if let Some(f) = r.facts.iter().find(|f| !f.contains("[source:")) {
        return Some(format!("fact without [source: …]: {f}"));
    }
    if let Some(Err(e)) = r.birth_date.as_deref().map(kb::parse_partial_date) {
        return Some(format!("birth_date: {e:#}"));
    }
    None
}

/// `names`: term keys of every card name; such terms are dropped on import, so not a difference.
fn differences(r: &Record, c: &Card, names: &HashSet<String>) -> Vec<String> {
    let mut out = Vec::new();
    for (field, new, old) in [
        ("name", Some(&r.name), Some(&c.name)),
        ("wikidata", r.wikidata.as_ref(), c.wikidata.as_ref()),
        ("position", r.position.as_ref(), c.position.as_ref()),
        (
            "nationality",
            r.nationality.as_ref(),
            c.nationality.as_ref(),
        ),
        ("birth_date", r.birth_date.as_ref(), c.birth_date.as_ref()),
    ] {
        if let Some(new) = new
            && Some(new) != old
        {
            let old = old.map_or("(none)".into(), |o| format!("'{o}'"));
            out.push(format!("{field}: card {old}, import '{new}'"));
        }
    }
    for rel in &r.relations {
        let held = c
            .relations
            .iter()
            .any(|x| x.kind == rel.kind && x.target == rel.target && x.until == rel.until);
        if !held {
            let same_kind: Vec<String> = c
                .relations
                .iter()
                .filter(|x| x.kind == rel.kind)
                .map(|x| x.target.clone())
                .collect();
            out.push(format!(
                "relation {} → {} not on card (card has: {})",
                rel.kind,
                rel.target,
                if same_kind.is_empty() {
                    "none".into()
                } else {
                    same_kind.join(", ")
                }
            ));
        }
    }
    let known: HashSet<String> = c.terms().map(|(t, _)| kb::term_key(t)).collect();
    let new_terms: Vec<&str> = record_terms(r)
        .map(|(t, _)| t)
        .filter(|t| {
            let k = kb::term_key(t);
            !known.contains(&k) && !names.contains(&k)
        })
        .collect();
    if !new_terms.is_empty() {
        out.push(format!("terms not on card: {}", new_terms.join(", ")));
    }
    out
}

/// Name, aliases and nicknames (plain), then ambiguous aliases.
fn record_terms(r: &Record) -> impl Iterator<Item = (&str, bool)> {
    std::iter::once(r.name.as_str())
        .chain(r.aliases.iter().map(String::as_str))
        .chain(r.nicknames.iter().map(String::as_str))
        .map(|t| (t, false))
        .chain(r.ambiguous_aliases.iter().map(|t| (t.as_str(), true)))
}

#[derive(Clone, Copy)]
enum Slot {
    Alias,
    Nickname,
    Ambiguous,
}

pub fn plan(kb: &Kb, records: Vec<Record>) -> Plan {
    let mut p = Plan::default();

    // 1. Malformed records, duplicates in the file, cards that already exist
    let by_wikidata: HashMap<&str, &Card> = kb
        .cards
        .iter()
        .filter_map(|c| c.wikidata.as_deref().map(|q| (q, c)))
        .collect();
    let names: HashSet<String> = kb.cards.iter().map(|c| kb::term_key(&c.name)).collect();
    let mut seen = HashSet::new();
    let mut candidates = Vec::new();
    for r in records {
        if let Some(why) = record_problem(&r) {
            p.skipped.push((r.id, why));
        } else if !seen.insert(r.id.clone()) {
            p.skipped.push((r.id, "id listed twice in the file".into()));
        } else if let Some(c) = kb.index_of(&r.id).map(|i| &kb.cards[i]).or_else(|| {
            r.wikidata
                .as_deref()
                .and_then(|q| by_wikidata.get(q).copied())
        }) {
            p.existing
                .push((r.id.clone(), c.id.clone(), differences(&r, c, &names)));
        } else {
            candidates.push(r);
        }
    }

    // 2. Relation targets must exist (in the KB or in this file)
    let new_ids: HashSet<String> = candidates.iter().map(|r| r.id.clone()).collect();
    candidates.retain(|r| {
        let missing: Vec<&str> = r
            .relations
            .iter()
            .filter(|x| kb.index_of(&x.target).is_none() && !new_ids.contains(&x.target))
            .map(|x| x.target.as_str())
            .collect();
        if missing.is_empty() {
            return true;
        }
        p.skipped.push((
            r.id.clone(),
            format!("relation target(s) not found: {}", missing.join(", ")),
        ));
        false
    });

    // 3. Names: never ambiguous, so a name already used anywhere blocks the record
    let mut existing_terms: HashMap<String, Vec<(&Card, bool)>> = HashMap::new();
    let mut existing_names: HashMap<String, &Card> = HashMap::new();
    for c in &kb.cards {
        existing_names.insert(kb::term_key(&c.name), c);
        for (t, amb) in c.terms() {
            existing_terms
                .entry(kb::term_key(t))
                .or_default()
                .push((c, amb));
        }
    }
    let mut name_count: HashMap<String, usize> = HashMap::new();
    for r in &candidates {
        *name_count.entry(kb::term_key(&r.name)).or_default() += 1;
    }
    candidates.retain(|r| {
        let key = kb::term_key(&r.name);
        let why = if let Some(owners) = existing_terms.get(&key) {
            let ids: Vec<&str> = owners.iter().map(|(c, _)| c.id.as_str()).collect();
            format!("name '{}' is already a term of {}", r.name, ids.join(", "))
        } else if name_count[&key] > 1 {
            format!("name '{}' is shared by several records in the file", r.name)
        } else {
            return true;
        };
        p.skipped.push((r.id.clone(), why));
        false
    });
    let new_names: HashSet<String> = candidates.iter().map(|r| kb::term_key(&r.name)).collect();

    // 4. Other terms: drop if they equal a name, make ambiguous if shared
    let mut owners: HashMap<String, HashSet<usize>> = HashMap::new();
    for (i, r) in candidates.iter().enumerate() {
        for (t, _) in record_terms(r) {
            owners.entry(kb::term_key(t)).or_default().insert(i);
        }
    }
    for mut r in candidates {
        let mut notes = Vec::new();
        let (mut aliases, mut nicknames, mut ambiguous) = (Vec::new(), Vec::new(), Vec::new());
        let mut own = HashSet::from([kb::term_key(&r.name)]);
        let terms: Vec<(String, Slot)> = r
            .aliases
            .drain(..)
            .map(|t| (t, Slot::Alias))
            .chain(r.nicknames.drain(..).map(|t| (t, Slot::Nickname)))
            .chain(r.ambiguous_aliases.drain(..).map(|t| (t, Slot::Ambiguous)))
            .collect();
        for (t, slot) in terms {
            let key = kb::term_key(&t);
            if t.trim().is_empty() || !own.insert(key.clone()) {
                continue;
            }
            if let Some(c) = existing_names.get(&key) {
                notes.push(format!("dropped '{t}': it is the name of {}", c.id));
                continue;
            }
            if new_names.contains(&key) {
                notes.push(format!("dropped '{t}': it is the name of another new card"));
                continue;
            }
            let shared_existing = existing_terms.get(&key);
            for (c, held_amb) in shared_existing.into_iter().flatten() {
                if !held_amb {
                    p.mark_ambiguous
                        .entry(c.id.clone())
                        .or_default()
                        .insert(t.clone());
                }
            }
            let shared = shared_existing.is_some() || owners.get(&key).is_some_and(|s| s.len() > 1);
            match slot {
                Slot::Ambiguous => ambiguous.push(t),
                _ if shared => {
                    notes.push(format!("'{t}' is shared with another card: made ambiguous"));
                    ambiguous.push(t);
                }
                Slot::Alias => aliases.push(t),
                Slot::Nickname => nicknames.push(t),
            }
        }
        r.aliases = aliases;
        r.nicknames = nicknames;
        r.ambiguous_aliases = ambiguous;
        p.create.push((r, notes));
    }
    p
}

fn toml_str(s: &str) -> String {
    toml::Value::String(s.to_string()).to_string()
}

fn toml_list(v: &[String]) -> String {
    let items: Vec<String> = v.iter().map(|s| toml_str(s)).collect();
    format!("[{}]", items.join(", "))
}

/// The card file for a record, dated `today`.
pub fn render(r: &Record, today: Date) -> String {
    let mut s = String::from("+++\n");
    let _ = writeln!(s, "id = {}", toml_str(&r.id));
    let _ = writeln!(s, "kind = \"{}\"", r.kind);
    let _ = writeln!(s, "name = {}", toml_str(&r.name));
    for (key, list) in [
        ("aliases", &r.aliases),
        ("nicknames", &r.nicknames),
        ("ambiguous_aliases", &r.ambiguous_aliases),
    ] {
        if !list.is_empty() {
            let _ = writeln!(s, "{key} = {}", toml_list(list));
        }
    }
    for (key, value) in [
        ("wikidata", &r.wikidata),
        ("position", &r.position),
        ("nationality", &r.nationality),
        ("birth_date", &r.birth_date),
    ] {
        if let Some(v) = value {
            let _ = writeln!(s, "{key} = {}", toml_str(v));
        }
    }
    let _ = writeln!(s, "updated = {today}");
    for rel in &r.relations {
        let _ = write!(
            s,
            "\n[[relations]]\nkind = {}\ntarget = {}\n",
            toml_str(&rel.kind),
            toml_str(&rel.target)
        );
        for (key, value) in [("since", &rel.since), ("until", &rel.until)] {
            if let Some(v) = value {
                let _ = writeln!(s, "{key} = {}", toml_str(v));
            }
        }
    }
    s.push_str("+++\n\n## Facts\n");
    for f in &r.facts {
        let _ = writeln!(s, "- {f}");
    }
    s
}

/// Markdown report of a plan, for `kb/_proposals/<area>/`.
pub fn report(p: &Plan, area: &str, file: &Path, today: Date, dry_run: bool) -> String {
    let mut s = String::new();
    let _ = writeln!(
        s,
        "# KB import {today} — area {area}{}\n\nSource: `{}`. {} created, {} already in the KB, {} skipped, {} existing card(s) to fix.\n",
        if dry_run { " (dry run)" } else { "" },
        file.display(),
        p.create.len(),
        p.existing.len(),
        p.skipped.len(),
        p.mark_ambiguous.len()
    );
    if !p.mark_ambiguous.is_empty() {
        s.push_str("## Existing cards: move these terms to `ambiguous_aliases`\n\n");
        for (id, terms) in &p.mark_ambiguous {
            let t: Vec<&str> = terms.iter().map(String::as_str).collect();
            let _ = writeln!(s, "- {id}: {}", t.join(", "));
        }
        s.push('\n');
    }
    let changed: Vec<_> = p
        .existing
        .iter()
        .filter(|(_, _, d)| !d.is_empty())
        .collect();
    if !changed.is_empty() {
        s.push_str("## Existing cards that differ from the import (not changed)\n\n");
        for (rid, cid, diffs) in changed {
            let _ = writeln!(s, "- {cid} (record {rid})");
            for d in diffs {
                let _ = writeln!(s, "  - {d}");
            }
        }
        s.push('\n');
    }
    if !p.skipped.is_empty() {
        s.push_str("## Skipped records\n\n");
        for (id, why) in &p.skipped {
            let _ = writeln!(s, "- {id}: {why}");
        }
        s.push('\n');
    }
    let notes: Vec<_> = p
        .create
        .iter()
        .filter(|(r, n)| !n.is_empty() || !r.review.is_empty())
        .collect();
    if !notes.is_empty() {
        s.push_str("## New cards to review\n\n");
        for (r, n) in notes {
            let _ = writeln!(s, "- {} ({})", r.id, r.name);
            for line in n.iter().chain(&r.review) {
                let _ = writeln!(s, "  - {line}");
            }
        }
        s.push('\n');
    }
    s
}

/// Runs an import for an area. Returns the report path (None on a dry run).
pub fn run(
    root: &Path,
    area: &str,
    file: &Path,
    today: Date,
    dry_run: bool,
) -> Result<Option<PathBuf>> {
    let kb = Kb::load(root, area)?;
    let records = read_records(file)?;
    let total = records.len();
    let plan = plan(&kb, records);
    let text = report(&plan, area, file, today, dry_run);
    println!(
        "{total} records: {} to create, {} already in the KB, {} skipped, {} existing card(s) to fix",
        plan.create.len(),
        plan.existing.len(),
        plan.skipped.len(),
        plan.mark_ambiguous.len()
    );
    if dry_run {
        print!("\n{text}");
        return Ok(None);
    }

    // Render and parse every card before writing any of them.
    let area_dir = root.join("kb").join(area);
    let mut files = Vec::new();
    for (r, _) in &plan.create {
        let path = area_dir.join(r.kind.dir()).join(format!("{}.md", r.id));
        if path.exists() {
            bail!("{} exists but is not a loaded card", path.display());
        }
        let body = render(r, today);
        kb::parse_card(&body, &path).with_context(|| format!("rendered card {}", r.id))?;
        files.push((path, body));
    }
    for (path, body) in &files {
        fs::create_dir_all(path.parent().expect("card path has a parent"))?;
        fs::write(path, body).with_context(|| format!("cannot write {}", path.display()))?;
    }
    let dir = root.join("kb").join("_proposals").join(area);
    fs::create_dir_all(&dir)?;
    let out = dir.join(format!("import-{today}.md"));
    fs::write(&out, text).with_context(|| format!("cannot write {}", out.display()))?;
    println!("wrote {} cards; report: {}", files.len(), out.display());
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEMO: &str = "tests/fixtures/kb/demo";

    fn demo_kb() -> Kb {
        Kb::load_from(Path::new("kb/relations.toml"), &[PathBuf::from(DEMO)]).unwrap()
    }

    fn rec(json: &str) -> Record {
        serde_json::from_str(json).unwrap()
    }

    fn day() -> Date {
        "2026-12-08".parse().unwrap()
    }

    const NEW: &str = r#"{"id": "new-wing", "kind": "player", "name": "New Wing",
        "aliases": ["Wingman", "Ñandu", "Demo Center", "Twin"], "nicknames": ["The Wing"],
        "ambiguous_aliases": ["Wing"], "wikidata": "Q1", "position": "SF", "birth_date": "2001-02",
        "relations": [{"kind": "plays_for", "target": "los-angeles-lakers"}],
        "facts": ["(2026-12-08) On the roster. [source: test]"], "review": ["check me"]}"#;

    #[test]
    fn records_are_strict() {
        assert!(serde_json::from_str::<Record>(&NEW.replace("\"review\"", "\"height\"")).is_err());
    }

    #[test]
    fn plan_skips_diffs_and_adjusts_terms() {
        let records = vec![
            rec(NEW),
            rec(
                r#"{"id": "other-wing", "kind": "player", "name": "Other Wing", "aliases": ["Twin"]}"#,
            ),
            rec(
                r#"{"id": "demo-guard", "kind": "player", "name": "Demo Guard", "position": "PG",
                "relations": [{"kind": "plays_for", "target": "los-angeles-clippers"}]}"#,
            ),
            rec(r#"{"id": "Bad Id", "kind": "player", "name": "X"}"#),
            rec(
                r#"{"id": "no-source", "kind": "player", "name": "No Source", "facts": ["plain"]}"#,
            ),
            rec(r#"{"id": "lost", "kind": "player", "name": "Lost",
                "relations": [{"kind": "plays_for", "target": "nowhere"}]}"#),
            rec(r#"{"id": "clipper", "kind": "player", "name": "Clippers"}"#),
            rec(r#"{"id": "other-wing", "kind": "player", "name": "Again"}"#),
        ];
        let p = plan(&demo_kb(), records);

        let skipped: Vec<&str> = p.skipped.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(
            skipped,
            ["Bad Id", "no-source", "other-wing", "lost", "clipper"]
        );
        assert!(p.skipped[2].1.contains("listed twice"));
        assert!(
            p.skipped[4]
                .1
                .contains("already a term of los-angeles-clippers")
        );

        let (rid, cid, diffs) = &p.existing[0];
        assert_eq!((rid.as_str(), cid.as_str()), ("demo-guard", "demo-guard"));
        assert!(
            diffs
                .iter()
                .any(|d| d.contains("plays_for → los-angeles-clippers not on card")),
            "{diffs:?}"
        );

        let (wing, notes) = &p.create[0];
        assert_eq!(wing.aliases, ["Wingman"]);
        assert_eq!(wing.nicknames, ["The Wing"]);
        assert_eq!(wing.ambiguous_aliases, ["Ñandu", "Twin", "Wing"]);
        assert!(
            notes.iter().any(|n| n.contains("dropped 'Demo Center'")),
            "{notes:?}"
        );
        assert_eq!(p.create[1].0.ambiguous_aliases, ["Twin"]);
        assert_eq!(
            p.mark_ambiguous["demo-forward"],
            BTreeSet::from(["Ñandu".to_string()])
        );
    }

    #[test]
    fn run_writes_valid_cards_and_is_idempotent() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join("kb/demo")).unwrap();
        fs::copy("kb/relations.toml", root.join("kb/relations.toml")).unwrap();
        for kind in ["teams", "players", "coaches"] {
            let dir = root.join("kb/demo").join(kind);
            fs::create_dir_all(&dir).unwrap();
            for f in fs::read_dir(Path::new(DEMO).join(kind)).unwrap() {
                let f = f.unwrap().path();
                fs::copy(&f, dir.join(f.file_name().unwrap())).unwrap();
            }
        }
        let file = root.join("import.json");
        fs::write(&file, format!("[{NEW}]")).unwrap();

        assert!(run(root, "demo", &file, day(), true).unwrap().is_none());
        assert!(
            !root.join("kb/demo/players/new-wing.md").exists(),
            "dry run writes nothing"
        );

        let report = run(root, "demo", &file, day(), false).unwrap().unwrap();
        let text = fs::read_to_string(report).unwrap();
        assert!(
            text.contains("demo-forward: Ñandu") && text.contains("check me"),
            "{text}"
        );
        let card = fs::read_to_string(root.join("kb/demo/players/new-wing.md")).unwrap();
        assert!(
            card.contains("updated = 2026-12-08") && card.contains("- (2026-12-08) On the roster.")
        );

        let kb = Kb::load(root, "demo").unwrap();
        let c = &kb.cards[kb.index_of("new-wing").unwrap()];
        assert_eq!(c.birth_date.as_deref(), Some("2001-02"));
        assert_eq!(c.relations[0].target, "los-angeles-lakers");
        // Only the expected issue: demo-forward still holds "Ñandú" as a plain alias.
        let issues: Vec<String> = kb.validate().into_iter().map(|i| i.message).collect();
        assert!(
            issues.iter().all(|m| m.contains("term 'nandu' is shared")),
            "{issues:#?}"
        );

        let again = plan(&kb, read_records(&file).unwrap());
        assert!(again.create.is_empty());
        assert_eq!(again.existing.len(), 1);
        assert!(again.existing[0].2.is_empty(), "{:?}", again.existing[0].2);
    }
}
