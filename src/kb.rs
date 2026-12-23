//! Knowledge base (source K): cards, relation kinds, validation, alias index and temporal graph.
//! Format and rules: docs/PLAN.md §5. Data sources: ADR 009. Matching and graph rules: ADR 010.
//!
//! Cards live in `kb/<area>/<kind dir>/<id>.md` and `kb/common/<kind dir>/<id>.md`: TOML front matter
//! between `+++` lines, then Markdown facts. Nothing here knows about a specific area.

use crate::dedup::{Entities, strip_accents};
use aho_corasick::{AhoCorasick, AhoCorasickBuilder, MatchKind};
use anyhow::{Context, Result, bail};
use jiff::civil::Date;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------------------------------------
// Data model
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Team,
    Player,
    Coach,
    Executive,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Team, Kind::Player, Kind::Coach, Kind::Executive];

    /// Folder holding this kind's cards.
    pub fn dir(self) -> &'static str {
        match self {
            Kind::Team => "teams",
            Kind::Player => "players",
            Kind::Coach => "coaches",
            Kind::Executive => "executives",
        }
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Kind::Team => "team",
            Kind::Player => "player",
            Kind::Coach => "coach",
            Kind::Executive => "executive",
        };
        f.write_str(s)
    }
}

/// Front matter of a card. Kind-specific fields are checked in [`Kb::validate`].
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Card {
    pub id: String,
    pub kind: Kind,
    pub name: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub nicknames: Vec<String>,
    /// Terms shared with other cards (or common words): they count only with context.
    #[serde(default)]
    pub ambiguous_aliases: Vec<String>,
    /// Wikidata item id (`Q…`), the import key (ADR 009).
    pub wikidata: Option<String>,
    /// Team only.
    pub conference: Option<String>,
    /// Team only: the league's short code (e.g. "LAL"), exported to consumers.
    pub abbr: Option<String>,
    /// Team only: the league's official name when it differs from `name` (e.g. "LA Clippers").
    pub official_name: Option<String>,
    /// Team only: public roster page, used for compare-only validation (ADR 009).
    pub roster_url: Option<String>,
    /// Player only.
    pub position: Option<String>,
    /// ISO 3166-1 alpha-2; not for teams.
    pub nationality: Option<String>,
    /// `YYYY[-MM[-DD]]`; not for teams.
    pub birth_date: Option<String>,
    pub updated: toml::value::Datetime,
    #[serde(default)]
    pub relations: Vec<Relation>,
    /// Markdown after the front matter.
    #[serde(skip)]
    pub body: String,
    #[serde(skip)]
    pub path: PathBuf,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Relation {
    pub kind: String,
    pub target: String,
    /// `YYYY[-MM[-DD]]`, inclusive.
    pub since: Option<String>,
    /// `YYYY[-MM[-DD]]`, exclusive (the day the relation ended).
    pub until: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tense {
    Current,
    Past,
}

/// One entry of `kb/relations.toml`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelationKind {
    pub inverse: Option<String>,
    #[serde(default)]
    pub symmetric: bool,
    #[serde(default)]
    pub derived: bool,
    #[serde(default)]
    pub subject: Vec<Kind>,
    #[serde(default)]
    pub object: Vec<Kind>,
    pub tense: Option<Tense>,
    pub exclusive: Option<String>,
}

/// Validity interval, half-open: `since <= d < until`. `None` = unbounded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    pub since: Option<Date>,
    pub until: Option<Date>,
}

impl Span {
    pub fn contains(&self, d: Date) -> bool {
        self.since.is_none_or(|s| s <= d) && self.until.is_none_or(|u| d < u)
    }

    pub fn overlaps(&self, o: &Span) -> bool {
        let before = |a: Option<Date>, b: Option<Date>| match (a, b) {
            (Some(a), Some(b)) => a < b,
            _ => true,
        };
        before(self.since, o.until) && before(o.since, self.until)
    }
}

/// Parses `YYYY`, `YYYY-MM` or `YYYY-MM-DD` to the first day of that period.
pub fn parse_partial_date(s: &str) -> Result<Date> {
    let parts: Vec<&str> = s.split('-').collect();
    let num = |p: &str, len: usize| -> Result<i16> {
        if p.len() != len || !p.chars().all(|c| c.is_ascii_digit()) {
            bail!("'{s}' is not YYYY[-MM[-DD]]");
        }
        Ok(p.parse()?)
    };
    let (y, m, d) = match parts.as_slice() {
        [y] => (num(y, 4)?, 1, 1),
        [y, m] => (num(y, 4)?, num(m, 2)?, 1),
        [y, m, d] => (num(y, 4)?, num(m, 2)?, num(d, 2)?),
        _ => bail!("'{s}' is not YYYY[-MM[-DD]]"),
    };
    Date::new(y, m as i8, d as i8).with_context(|| format!("'{s}' is not a valid date"))
}

fn relation_span(r: &Relation) -> Result<Span> {
    Ok(Span {
        since: r.since.as_deref().map(parse_partial_date).transpose()?,
        until: r.until.as_deref().map(parse_partial_date).transpose()?,
    })
}

// ---------------------------------------------------------------------------------------------
// Loading
// ---------------------------------------------------------------------------------------------

pub struct Kb {
    pub cards: Vec<Card>,
    pub kinds: BTreeMap<String, RelationKind>,
    by_id: HashMap<String, usize>,
}

/// Splits `+++\n<toml>\n+++\n<body>` and parses the front matter.
pub fn parse_card(text: &str, path: &Path) -> Result<Card> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Some(rest) = text
        .strip_prefix("+++\n")
        .or_else(|| text.strip_prefix("+++\r\n"))
    else {
        bail!("{}: card must start with a '+++' line", path.display());
    };
    let mut front = String::new();
    let mut body = None;
    let mut lines = rest.split_inclusive('\n');
    for line in lines.by_ref() {
        if line.trim_end() == "+++" {
            body = Some(lines.collect::<String>());
            break;
        }
        front.push_str(line);
    }
    let Some(body) = body else {
        bail!("{}: front matter is not closed with '+++'", path.display());
    };
    let mut card: Card = toml::from_str(&front)
        .with_context(|| format!("{}: invalid front matter", path.display()))?;
    card.body = body;
    card.path = path.to_path_buf();
    Ok(card)
}

fn markdown_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .with_context(|| format!("cannot read {}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    entries.sort();
    for p in entries {
        let name = p.file_name().unwrap_or_default().to_string_lossy();
        if name.starts_with('_') || name.starts_with('.') {
            continue;
        }
        if p.is_dir() {
            markdown_files(&p, out)?;
        } else if p.extension().is_some_and(|e| e == "md") && name != "README.md" {
            out.push(p);
        }
    }
    Ok(())
}

impl Kb {
    /// Loads `kb/relations.toml`, the area's cards and `kb/common/`.
    pub fn load(root: &Path, area: &str) -> Result<Self> {
        let kb = root.join("kb");
        Self::load_from(
            &kb.join("relations.toml"),
            &[kb.join(area), kb.join("common")],
        )
    }

    /// Loads every card under `dirs` (recursively). All parse errors are reported together.
    pub fn load_from(relations: &Path, dirs: &[PathBuf]) -> Result<Self> {
        let text = fs::read_to_string(relations)
            .with_context(|| format!("cannot read {}", relations.display()))?;
        let kinds: BTreeMap<String, RelationKind> = toml::from_str(&text)
            .with_context(|| format!("invalid TOML in {}", relations.display()))?;
        check_relation_kinds(&kinds).with_context(|| relations.display().to_string())?;

        let mut files = Vec::new();
        for d in dirs {
            markdown_files(d, &mut files)?;
        }
        let mut cards = Vec::new();
        let mut errors = Vec::new();
        for f in files {
            let parsed = fs::read_to_string(&f)
                .with_context(|| format!("cannot read {}", f.display()))
                .and_then(|t| parse_card(&t, &f));
            match parsed {
                Ok(c) => cards.push(c),
                Err(e) => errors.push(format!("{e:#}")),
            }
        }
        if !errors.is_empty() {
            bail!("invalid KB cards:\n  - {}", errors.join("\n  - "));
        }
        Ok(Self::from_cards(cards, kinds))
    }

    pub fn from_cards(cards: Vec<Card>, kinds: BTreeMap<String, RelationKind>) -> Self {
        let mut by_id = HashMap::new();
        for (i, c) in cards.iter().enumerate() {
            by_id.entry(c.id.clone()).or_insert(i);
        }
        Kb {
            cards,
            kinds,
            by_id,
        }
    }

    pub fn index_of(&self, id: &str) -> Option<usize> {
        self.by_id.get(id).copied()
    }

    pub fn count(&self, kind: Kind) -> usize {
        self.cards.iter().filter(|c| c.kind == kind).count()
    }
}

fn check_relation_kinds(kinds: &BTreeMap<String, RelationKind>) -> Result<()> {
    let mut errors = Vec::new();
    let mut inverses = HashSet::new();
    for (name, k) in kinds {
        match (&k.inverse, k.symmetric) {
            (Some(_), true) => errors.push(format!("{name}: inverse and symmetric are exclusive")),
            (None, false) => errors.push(format!("{name}: needs an inverse or symmetric = true")),
            (Some(inv), false) => {
                if kinds.contains_key(inv) {
                    errors.push(format!("{name}: inverse '{inv}' is also a relation kind"));
                }
                if !inverses.insert(inv.clone()) {
                    errors.push(format!("{name}: inverse '{inv}' is used twice"));
                }
            }
            (None, true) => {}
        }
        if k.derived && (k.tense.is_some() || k.exclusive.is_some()) {
            errors.push(format!(
                "{name}: a derived relation takes no tense or exclusive"
            ));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        bail!("invalid relation kinds: {}", errors.join("; "))
    }
}

// ---------------------------------------------------------------------------------------------
// Validation (`kb validate`)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone)]
pub struct Issue {
    pub severity: Severity,
    /// Card id (or file name when the id is unusable).
    pub card: String,
    pub message: String,
}

pub(crate) fn is_slug(s: &str) -> bool {
    !s.is_empty()
        && s.split('-').all(|p| {
            !p.is_empty()
                && p.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

/// Terms written without lowercase letters ("LA", "OKC") match case-sensitively, so a common word
/// with the same letters ("la") does not trigger them.
fn is_acronym(term: &str) -> bool {
    term.chars().any(char::is_uppercase) && !term.chars().any(char::is_lowercase)
}

/// Lookup key of a term: accent-free, and lowercase unless it is an acronym.
pub(crate) fn term_key(term: &str) -> String {
    let t = strip_accents(term.trim());
    if is_acronym(&t) { t } else { t.to_lowercase() }
}

impl Card {
    /// Every matchable term with its ambiguity: name, aliases and nicknames, then ambiguous aliases.
    pub fn terms(&self) -> impl Iterator<Item = (&str, bool)> {
        std::iter::once(self.name.as_str())
            .chain(self.aliases.iter().map(String::as_str))
            .chain(self.nicknames.iter().map(String::as_str))
            .map(|t| (t, false))
            .chain(self.ambiguous_aliases.iter().map(|t| (t.as_str(), true)))
    }
}

impl Kb {
    /// Every problem in the loaded KB, errors first. Never modifies cards.
    pub fn validate(&self) -> Vec<Issue> {
        let mut issues = Vec::new();
        let mut push = |sev, card: &str, msg: String| {
            issues.push(Issue {
                severity: sev,
                card: card.to_string(),
                message: msg,
            })
        };
        use Severity::{Error, Warning};

        let mut seen_ids: HashMap<&str, &Path> = HashMap::new();
        let mut seen_abbr: HashMap<&str, &str> = HashMap::new();
        // term key → (card id, ambiguous) for cross-card collisions
        let mut terms: BTreeMap<String, Vec<(&str, bool)>> = BTreeMap::new();

        for c in &self.cards {
            let id = c.id.as_str();
            // Identity and location
            if !is_slug(id) {
                push(
                    Error,
                    id,
                    "id must be lowercase ASCII words joined by '-'".into(),
                );
            }
            let stem = c.path.file_stem().map(|s| s.to_string_lossy().into_owned());
            if stem.as_deref().is_some_and(|s| s != id) {
                push(Error, id, format!("file name must be '{id}.md'"));
            }
            let dir = c
                .path
                .parent()
                .and_then(|p| p.file_name())
                .map(|s| s.to_string_lossy());
            if dir.as_deref().is_some_and(|d| d != c.kind.dir()) {
                push(
                    Error,
                    id,
                    format!("a {} card must be in a '{}/' folder", c.kind, c.kind.dir()),
                );
            }
            if let Some(first) = seen_ids.insert(id, &c.path) {
                push(
                    Error,
                    id,
                    format!("duplicate id (also in {})", first.display()),
                );
            }

            // Kind-specific attributes
            let team = c.kind == Kind::Team;
            for (field, set, allowed) in [
                ("conference", c.conference.is_some(), team),
                ("roster_url", c.roster_url.is_some(), team),
                ("abbr", c.abbr.is_some(), team),
                ("official_name", c.official_name.is_some(), team),
                ("position", c.position.is_some(), c.kind == Kind::Player),
                ("nationality", c.nationality.is_some(), !team),
                ("birth_date", c.birth_date.is_some(), !team),
            ] {
                if set && !allowed {
                    push(
                        Error,
                        id,
                        format!("'{field}' is not allowed on a {} card", c.kind),
                    );
                }
            }
            if let Some(n) = &c.nationality
                && !(n.len() == 2 && n.chars().all(|ch| ch.is_ascii_uppercase()))
            {
                push(
                    Error,
                    id,
                    format!("nationality '{n}' must be an ISO 3166-1 alpha-2 code"),
                );
            }
            if let Some(d) = &c.birth_date
                && let Err(e) = parse_partial_date(d)
            {
                push(Error, id, format!("birth_date: {e}"));
            }
            if let Some(q) = &c.wikidata
                && !(q.starts_with('Q')
                    && q.len() > 1
                    && q[1..].chars().all(|ch| ch.is_ascii_digit()))
            {
                push(Error, id, format!("wikidata '{q}' must look like Q123"));
            }
            if let Some(a) = &c.abbr
                && let Some(other) = seen_abbr.insert(a, id)
            {
                push(Error, id, format!("abbr '{a}' is also used by {other}"));
            }
            if let Some(a) = &c.abbr
                && !((2..=4).contains(&a.len()) && a.chars().all(|ch| ch.is_ascii_uppercase()))
            {
                push(
                    Error,
                    id,
                    format!("abbr '{a}' must be 2-4 uppercase letters"),
                );
            }
            if c.official_name
                .as_deref()
                .is_some_and(|n| n.trim().is_empty() || n == c.name)
            {
                push(
                    Error,
                    id,
                    "official_name must differ from name (omit it when equal)".into(),
                );
            }
            if let Some(u) = &c.roster_url
                && !u.starts_with("https://")
            {
                push(Error, id, format!("roster_url '{u}' must be an https URL"));
            }

            // Terms within the card
            let mut own: HashMap<String, bool> = HashMap::new();
            for (t, amb) in c.terms() {
                if t.trim().is_empty() {
                    push(Error, id, "empty name or alias".into());
                    continue;
                }
                match own.insert(term_key(t), amb) {
                    Some(prev) if prev != amb => push(
                        Error,
                        id,
                        format!("'{t}' is both a plain and an ambiguous alias"),
                    ),
                    Some(_) => push(Warning, id, format!("'{t}' is listed twice")),
                    None => terms.entry(term_key(t)).or_default().push((id, amb)),
                }
            }

            // Relations
            let mut groups: HashMap<&str, Vec<(Span, &Relation)>> = HashMap::new();
            let mut seen_rel = HashSet::new();
            for r in &c.relations {
                let what = format!("relation {} → {}", r.kind, r.target);
                let Some(k) = self.kinds.get(&r.kind) else {
                    push(Error, id, format!("{what}: unknown relation kind"));
                    continue;
                };
                if k.derived {
                    push(
                        Error,
                        id,
                        format!("{what}: derived relations are computed, not written"),
                    );
                }
                if !k.subject.is_empty() && !k.subject.contains(&c.kind) {
                    push(Error, id, format!("{what}: not allowed from a {}", c.kind));
                }
                match self.index_of(&r.target).map(|i| &self.cards[i]) {
                    None => push(Error, id, format!("{what}: target card does not exist")),
                    Some(t) if t.id == c.id => push(Error, id, format!("{what}: points to itself")),
                    Some(t) if !k.object.is_empty() && !k.object.contains(&t.kind) => {
                        push(Error, id, format!("{what}: target is a {}", t.kind))
                    }
                    Some(_) => {}
                }
                let span = match relation_span(r) {
                    Ok(s) => s,
                    Err(e) => {
                        push(Error, id, format!("{what}: {e:#}"));
                        continue;
                    }
                };
                if let (Some(s), Some(u)) = (span.since, span.until)
                    && s >= u
                {
                    push(Error, id, format!("{what}: since must be before until"));
                }
                match k.tense {
                    Some(Tense::Current) if r.until.is_some() => push(
                        Error,
                        id,
                        format!("{what}: current relation with 'until' (use the past kind)"),
                    ),
                    Some(Tense::Past) if r.until.is_none() => {
                        push(Error, id, format!("{what}: past relation needs 'until'"))
                    }
                    _ => {}
                }
                if !seen_rel.insert((&r.kind, &r.target, &r.since)) {
                    push(Warning, id, format!("{what}: listed twice"));
                }
                if let Some(g) = &k.exclusive {
                    groups.entry(g).or_default().push((span, r));
                }
            }
            for (group, rels) in groups {
                for (i, (sa, ra)) in rels.iter().enumerate() {
                    for (sb, rb) in &rels[i + 1..] {
                        if sa.overlaps(sb) {
                            push(
                                Error,
                                id,
                                format!(
                                    "overlapping {group}: {} → {} and {} → {} at the same time",
                                    ra.kind, ra.target, rb.kind, rb.target
                                ),
                            );
                        }
                    }
                }
            }

            // Facts: every bullet needs a source
            for line in c.body.lines() {
                let l = line.trim_start();
                if (l.starts_with("- ") || l.starts_with("* ")) && !l.contains("[source:") {
                    push(Error, id, format!("fact without [source: …]: {}", l.trim()));
                }
            }
        }

        for (key, owners) in &terms {
            let ids: Vec<&str> = owners.iter().map(|(id, _)| *id).collect();
            if ids.len() > 1 && owners.iter().any(|(_, amb)| !amb) {
                for (id, _) in owners {
                    push(
                        Error,
                        id,
                        format!(
                            "term '{key}' is shared by {}: list it in ambiguous_aliases of every card",
                            ids.join(", ")
                        ),
                    );
                }
            }
        }

        issues.sort_by_key(|i| i.severity);
        issues
    }
}

// ---------------------------------------------------------------------------------------------
// Temporal graph
// ---------------------------------------------------------------------------------------------

/// A relation valid on a date, read from `from`'s side (inverses included).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    pub kind: String,
}

impl Kb {
    /// Every written relation valid on `date`, plus its inverse. Invalid relations are skipped
    /// (`kb validate` reports them).
    pub fn edges_on(&self, date: Date) -> Vec<Edge> {
        let mut edges = Vec::new();
        for (from, c) in self.cards.iter().enumerate() {
            for r in &c.relations {
                let (Some(k), Some(to), Ok(span)) = (
                    self.kinds.get(&r.kind),
                    self.index_of(&r.target),
                    relation_span(r),
                ) else {
                    continue;
                };
                if k.derived || !span.contains(date) {
                    continue;
                }
                let inverse = if k.symmetric {
                    r.kind.clone()
                } else {
                    k.inverse.clone().unwrap_or_default()
                };
                edges.push(Edge {
                    from,
                    to,
                    kind: r.kind.clone(),
                });
                edges.push(Edge {
                    from: to,
                    to: from,
                    kind: inverse,
                });
            }
        }
        edges.dedup();
        edges
    }

    /// Relations written in card `card` that are valid on `date` (no inverses, no derived kinds).
    pub fn own_relations_on(&self, card: usize, date: Date) -> Vec<(&Relation, Span)> {
        self.cards[card]
            .relations
            .iter()
            .filter_map(|r| {
                let k = self.kinds.get(&r.kind)?;
                self.index_of(&r.target)?;
                let span = relation_span(r).ok()?;
                (!k.derived && span.contains(date)).then_some((r, span))
            })
            .collect()
    }

    /// Paths of 1–2 edges between every pair of `entities` on `date`. Each path is listed once,
    /// from the entity that comes first in `entities`.
    pub fn paths(&self, entities: &[usize], date: Date) -> Vec<Vec<Edge>> {
        let mut out: HashMap<usize, Vec<Edge>> = HashMap::new();
        for e in self.edges_on(date) {
            out.entry(e.from).or_default().push(e);
        }
        let none = Vec::new();
        let mut paths = Vec::new();
        for (i, &a) in entities.iter().enumerate() {
            for &b in &entities[i + 1..] {
                for e1 in out.get(&a).unwrap_or(&none) {
                    if e1.to == b {
                        paths.push(vec![e1.clone()]);
                        continue;
                    }
                    for e2 in out.get(&e1.to).unwrap_or(&none) {
                        if e2.to == b {
                            paths.push(vec![e1.clone(), e2.clone()]);
                        }
                    }
                }
            }
        }
        paths
    }

    /// `A -plays_for-> T -coached_by-> B`
    pub fn describe_path(&self, path: &[Edge]) -> String {
        let mut s = self.cards[path[0].from].name.clone();
        for e in path {
            s.push_str(&format!(" -{}-> {}", e.kind, self.cards[e.to].name));
        }
        s
    }
}

// ---------------------------------------------------------------------------------------------
// Alias index
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct Owner {
    card: usize,
    ambiguous: bool,
}

/// A loaded KB and its alias index: tags titles with entities for story grouping (ADR 013).
pub struct Tagger {
    pub kb: Kb,
    pub index: AliasIndex,
}

impl Tagger {
    pub fn new(kb: Kb) -> Result<Self> {
        let index = AliasIndex::build(&kb)?;
        Ok(Self { kb, index })
    }

    /// Ids of the cards `text` mentions on `date`, sorted (stored with the fact sheet).
    pub fn entity_ids(&self, text: &str, date: Date) -> Vec<String> {
        let mut ids: Vec<String> = self
            .index
            .scan(&self.kb, text, date)
            .mentions
            .iter()
            .map(|m| self.kb.cards[m.card].id.clone())
            .collect();
        ids.sort();
        ids.dedup();
        ids
    }

    pub fn entities(&self, text: &str, date: Date) -> Entities {
        let mut e = Entities::default();
        for m in self.index.scan(&self.kb, text, date).mentions {
            e.all.insert(m.card);
            if self.kb.cards[m.card].kind == Kind::Team {
                e.teams.insert(m.card);
            }
        }
        e
    }
}

/// Aho-Corasick over every card term. Matching is accent-insensitive, whole-word, and
/// case-insensitive except for acronyms ([`is_acronym`]).
pub struct AliasIndex {
    folded: AhoCorasick,
    folded_owners: Vec<Vec<Owner>>,
    exact: AhoCorasick,
    exact_owners: Vec<Vec<Owner>>,
}

/// One entity found in a text.
#[derive(Debug, Clone)]
pub struct Mention {
    pub card: usize,
    pub count: usize,
    /// Matched text (accent-free), first occurrence order.
    pub terms: Vec<String>,
    /// Only matched through ambiguous aliases, accepted thanks to a related entity.
    pub via_context: bool,
}

#[derive(Debug, Default)]
pub struct Scan {
    pub mentions: Vec<Mention>,
    /// Ambiguous terms that matched but had no context, with their candidate cards.
    pub unresolved: Vec<(String, Vec<usize>)>,
}

impl AliasIndex {
    pub fn build(kb: &Kb) -> Result<Self> {
        let mut folded: BTreeMap<String, Vec<Owner>> = BTreeMap::new();
        let mut exact: BTreeMap<String, Vec<Owner>> = BTreeMap::new();
        for (card, c) in kb.cards.iter().enumerate() {
            for (t, ambiguous) in c.terms() {
                let key = term_key(t);
                if key.is_empty() {
                    continue;
                }
                let map = if is_acronym(&key) {
                    &mut exact
                } else {
                    &mut folded
                };
                let owners = map.entry(key).or_default();
                if !owners.iter().any(|o| o.card == card) {
                    owners.push(Owner { card, ambiguous });
                }
            }
        }
        let build = |map: &BTreeMap<String, Vec<Owner>>, ci: bool| {
            AhoCorasickBuilder::new()
                .match_kind(MatchKind::Standard)
                .ascii_case_insensitive(ci)
                .build(map.keys())
                .context("cannot build the alias index")
        };
        Ok(AliasIndex {
            folded: build(&folded, true)?,
            exact: build(&exact, false)?,
            folded_owners: folded.into_values().collect(),
            exact_owners: exact.into_values().collect(),
        })
    }

    /// ADR 013 amendment: a leftover ambiguous nickname with a single candidate that is a team
    /// ("Spurs") counts when the same text names another team unambiguously ("Celtics stifle
    /// listless Spurs"): two teams in one headline are a game. Skipped when the next word is
    /// capitalised ("Magic Johnson"), which is more likely a person.
    fn team_opponent_confirms(
        &self,
        kb: &Kb,
        hay: &str,
        end: usize,
        owners: &[Owner],
        mentioned: &[usize],
    ) -> bool {
        let [only] = owners else {
            return false;
        };
        if kb.cards[only.card].kind != Kind::Team {
            return false;
        }
        let next = hay[end..].trim_start_matches(' ').chars().next();
        if next.is_some_and(char::is_uppercase) {
            return false;
        }
        mentioned
            .iter()
            .any(|&c| c != only.card && kb.cards[c].kind == Kind::Team)
    }

    /// Entities mentioned in `text` on `date`. Ambiguous aliases count only for a candidate that
    /// is also mentioned unambiguously or is related (on `date`) to an unambiguous mention.
    pub fn scan(&self, kb: &Kb, text: &str, date: Date) -> Scan {
        let hay = strip_accents(text);
        let is_word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric());

        // (start, end, owners), whole words only, longest non-overlapping first.
        let mut found: Vec<(usize, usize, &[Owner])> = Vec::new();
        for (ac, owners) in [
            (&self.folded, &self.folded_owners),
            (&self.exact, &self.exact_owners),
        ] {
            for m in ac.find_overlapping_iter(&hay) {
                let before = hay[..m.start()].chars().next_back();
                let after = hay[m.end()..].chars().next();
                if !is_word(before) && !is_word(after) {
                    found.push((m.start(), m.end(), &owners[m.pattern().as_usize()]));
                }
            }
        }
        found.sort_by_key(|&(s, e, _)| (std::cmp::Reverse(e - s), s));
        let mut taken: Vec<(usize, usize, &[Owner])> = Vec::new();
        for f in found {
            if taken.iter().all(|t| f.1 <= t.0 || t.1 <= f.0) {
                taken.push(f);
            }
        }
        taken.sort_by_key(|t| t.0);

        let mut by_card: BTreeMap<usize, Mention> = BTreeMap::new();
        let mut order = Vec::new();
        let mut add = |card: usize, term: &str, ctx: bool, order: &mut Vec<usize>| {
            let m = by_card.entry(card).or_insert_with(|| {
                order.push(card);
                Mention {
                    card,
                    count: 0,
                    terms: Vec::new(),
                    via_context: ctx,
                }
            });
            m.count += 1;
            m.via_context &= ctx;
            if !m.terms.iter().any(|t| t == term) {
                m.terms.push(term.to_string());
            }
        };

        let mut ambiguous = Vec::new();
        for &(s, e, owners) in &taken {
            let term = &hay[s..e];
            let direct: Vec<usize> = owners
                .iter()
                .filter(|o| !o.ambiguous)
                .map(|o| o.card)
                .collect();
            if direct.is_empty() {
                ambiguous.push((s, e, owners));
            } else {
                for c in direct {
                    add(c, term, false, &mut order);
                }
            }
        }

        // Candidate score = distinct unambiguous mentions related to it on `date`. The best
        // positive score wins (ties keep all); with no related candidate, one already mentioned
        // by name is accepted; otherwise the term stays unresolved.
        let anchors: HashSet<usize> = order.iter().copied().collect();
        let mut links: HashMap<usize, HashSet<usize>> = HashMap::new();
        let mut related: HashSet<(usize, usize)> = HashSet::new();
        if !ambiguous.is_empty() {
            for e in kb.edges_on(date) {
                if e.from == e.to {
                    continue;
                }
                related.insert((e.from, e.to));
                if anchors.contains(&e.from) {
                    links.entry(e.to).or_default().insert(e.from);
                }
            }
        }
        let score = |c: usize| links.get(&c).map_or(0, HashSet::len);
        let mut pending = Vec::new();
        for (s, e, owners) in ambiguous {
            let term = &hay[s..e];
            let best = owners.iter().map(|o| score(o.card)).max().unwrap_or(0);
            let ok: Vec<usize> = owners
                .iter()
                .map(|o| o.card)
                .filter(|&c| {
                    if best > 0 {
                        score(c) == best
                    } else {
                        anchors.contains(&c)
                    }
                })
                .collect();
            if ok.is_empty() {
                pending.push((s, e, owners));
            }
            for c in ok {
                add(c, term, true, &mut order);
            }
        }

        // Ambiguous terms still without context may confirm each other (ADR 013): a candidate
        // counts if another, different term left over names the same single card ("San Antonio …
        // Spurs") or a card related to it on `date` ("Spurs … Wembanyama"). Terms separated only
        // by spaces are skipped: they are likely one name without a card ("Magic Johnson").
        let mut unresolved = Vec::new();
        for (i, &(s, e, owners)) in pending.iter().enumerate() {
            let term = &hay[s..e];
            let supports = |c: usize| {
                pending.iter().enumerate().any(|(j, &(s2, e2, others))| {
                    if j == i {
                        return false;
                    }
                    let gap = if e <= s2 { &hay[e..s2] } else { &hay[e2..s] };
                    if gap.trim().is_empty() || hay[s2..e2].eq_ignore_ascii_case(term) {
                        return false;
                    }
                    let shared: Vec<usize> = owners
                        .iter()
                        .filter(|o| others.iter().any(|x| x.card == o.card))
                        .map(|o| o.card)
                        .collect();
                    shared == [c] || others.iter().any(|x| related.contains(&(c, x.card)))
                })
            };
            let ok: Vec<usize> = owners
                .iter()
                .map(|o| o.card)
                .filter(|&c| supports(c))
                .collect();
            let ok = if ok.is_empty() && self.team_opponent_confirms(kb, &hay, e, owners, &order) {
                vec![owners[0].card]
            } else {
                ok
            };
            if ok.is_empty() {
                unresolved.push((term.to_string(), owners.iter().map(|o| o.card).collect()));
            }
            for c in ok {
                add(c, term, true, &mut order);
            }
        }

        let mut mentions: Vec<Mention> = order.iter().map(|c| by_card[c].clone()).collect();
        mentions.sort_by_key(|m| std::cmp::Reverse(m.count));
        Scan {
            mentions,
            unresolved,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURES: &str = "tests/fixtures/kb";

    fn fixture_kb() -> Kb {
        Kb::load_from(
            Path::new("kb/relations.toml"),
            &[PathBuf::from(FIXTURES).join("demo")],
        )
        .unwrap()
    }

    fn day(s: &str) -> Date {
        s.parse().unwrap()
    }

    fn ids(kb: &Kb, scan: &Scan) -> Vec<String> {
        let mut v: Vec<String> = scan
            .mentions
            .iter()
            .map(|m| kb.cards[m.card].id.clone())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn real_relations_file_is_valid() {
        let text = fs::read_to_string("kb/relations.toml").unwrap();
        let kinds: BTreeMap<String, RelationKind> = toml::from_str(&text).unwrap();
        check_relation_kinds(&kinds).unwrap();
    }

    #[test]
    fn fixture_kb_is_valid() {
        let kb = fixture_kb();
        let issues = kb.validate();
        assert!(issues.is_empty(), "{issues:#?}");
        assert_eq!(kb.count(Kind::Team), 2);
        assert_eq!(kb.count(Kind::Player), 3);
        assert_eq!(kb.count(Kind::Coach), 1);
    }

    #[test]
    fn partial_dates_and_spans() {
        assert_eq!(parse_partial_date("2025").unwrap(), day("2025-01-01"));
        assert_eq!(parse_partial_date("2025-02").unwrap(), day("2025-02-01"));
        assert_eq!(parse_partial_date("2025-02-06").unwrap(), day("2025-02-06"));
        for bad in ["25", "2025-2", "2025-02-30", "2025/02", ""] {
            assert!(parse_partial_date(bad).is_err(), "{bad}");
        }
        let traded = day("2025-02-06");
        let before = Span {
            since: None,
            until: Some(traded),
        };
        let after = Span {
            since: Some(traded),
            until: None,
        };
        assert!(!before.overlaps(&after), "a trade day is not an overlap");
        assert!(before.contains(day("2025-02-05")) && !before.contains(traded));
        assert!(after.contains(traded));
        assert!(Span::default().overlaps(&after));
    }

    #[test]
    fn card_front_matter_is_strict() {
        let p = Path::new("x/players/a.md");
        let ok = "+++\nid = \"a\"\nkind = \"player\"\nname = \"A\"\nupdated = 2026-12-01\n+++\n\n## Facts\n";
        let card = parse_card(ok, p).unwrap();
        assert_eq!(card.body, "\n## Facts\n");
        let unknown = ok.replace("name = \"A\"", "name = \"A\"\nheight = 2");
        assert!(parse_card(&unknown, p).is_err());
        assert!(parse_card("id = \"a\"", p).is_err());
        assert!(parse_card("+++\nid = \"a\"\n", p).is_err());
    }

    fn card(path: &str, front: &str) -> Card {
        parse_card(
            &format!("+++\nupdated = 2026-12-01\n{front}\n+++\n"),
            Path::new(path),
        )
        .unwrap()
    }

    fn messages(cards: Vec<Card>) -> Vec<String> {
        let mut all = fixture_kb().cards;
        all.extend(cards);
        Kb::from_cards(all, fixture_kb().kinds)
            .validate()
            .into_iter()
            .map(|i| format!("{}: {}", i.card, i.message))
            .collect()
    }

    fn has(msgs: &[String], needle: &str) -> bool {
        msgs.iter().any(|m| m.contains(needle))
    }

    #[test]
    fn validate_checks_team_abbreviations_and_official_names() {
        let msgs = messages(vec![
            card(
                "teams/a-team.md",
                "id = \"a-team\"\nkind = \"team\"\nname = \"A Team\"\nabbr = \"Ab\"\nofficial_name = \"A Team\"",
            ),
            card(
                "teams/b-team.md",
                "id = \"b-team\"\nkind = \"team\"\nname = \"B Team\"\nabbr = \"BTM\"",
            ),
            card(
                "teams/c-team.md",
                "id = \"c-team\"\nkind = \"team\"\nname = \"C Team\"\nabbr = \"BTM\"",
            ),
            card(
                "players/p-one.md",
                "id = \"p-one\"\nkind = \"player\"\nname = \"P One\"\nabbr = \"PO\"",
            ),
        ]);
        assert!(
            has(&msgs, "a-team: abbr 'Ab' must be 2-4 uppercase letters"),
            "{msgs:#?}"
        );
        assert!(
            has(&msgs, "a-team: official_name must differ from name"),
            "{msgs:#?}"
        );
        assert!(
            has(&msgs, "c-team: abbr 'BTM' is also used by b-team"),
            "{msgs:#?}"
        );
        assert!(has(&msgs, "p-one: 'abbr' is not allowed"), "{msgs:#?}");
        assert!(!msgs.iter().any(|m| m.starts_with("b-team")), "{msgs:#?}");
    }

    #[test]
    fn validate_reports_relation_problems() {
        let msgs = messages(vec![card(
            "d/players/bad-player.md",
            r#"id = "bad-player"
kind = "player"
name = "Bad Player"
[[relations]]
kind = "plays_for"
target = "nowhere"
[[relations]]
kind = "coaches"
target = "los-angeles-lakers"
[[relations]]
kind = "teammate_of"
target = "demo-guard"
[[relations]]
kind = "played_for"
target = "los-angeles-clippers"
since = "2020"
[[relations]]
kind = "plays_for"
target = "los-angeles-lakers"
until = "2021""#,
        )]);
        for needle in [
            "plays_for → nowhere: target card does not exist",
            "coaches → los-angeles-lakers: not allowed from a player",
            "derived relations are computed",
            "past relation needs 'until'",
            "current relation with 'until'",
            "overlapping team_membership",
        ] {
            assert!(has(&msgs, needle), "missing '{needle}' in {msgs:#?}");
        }
    }

    #[test]
    fn validate_reports_identity_alias_and_fact_problems() {
        let mut c = card(
            "d/teams/Wrong.md",
            r#"id = "Wrong"
kind = "player"
name = "Lakers"
aliases = ["Wrong Guy", "wrong guy"]
ambiguous_aliases = ["Wrong Guy"]
conference = "West""#,
        );
        c.body = "## Facts\n- A fact with no source.\n".into();
        let msgs = messages(vec![c]);
        for needle in [
            "id must be lowercase",
            "a player card must be in a 'players/' folder",
            "'conference' is not allowed on a player card",
            "is both a plain and an ambiguous alias",
            "term 'lakers' is shared by",
            "fact without [source:",
        ] {
            assert!(has(&msgs, needle), "missing '{needle}' in {msgs:#?}");
        }
    }

    #[test]
    fn scan_matches_whole_words_without_accents() {
        let kb = fixture_kb();
        let idx = AliasIndex::build(&kb).unwrap();
        let s = idx.scan(
            &kb,
            "Gran noche de Ñandú Pérez: ÑANDU anota 30 ante los Lakers.",
            day("2026-12-01"),
        );
        assert_eq!(ids(&kb, &s), ["demo-forward", "los-angeles-lakers"]);
        let forward = s
            .mentions
            .iter()
            .find(|m| kb.cards[m.card].id == "demo-forward")
            .unwrap();
        assert_eq!(forward.count, 2);
        // No match inside a longer word.
        let s = idx.scan(&kb, "Lakersmania en la ciudad", day("2026-12-01"));
        assert!(s.mentions.is_empty(), "{:?}", s.mentions);
    }

    #[test]
    fn longest_term_wins() {
        let kb = fixture_kb();
        let idx = AliasIndex::build(&kb).unwrap();
        // "Los Angeles Clippers" must not also count as the ambiguous "Los Angeles".
        let s = idx.scan(&kb, "Los Angeles Clippers win", day("2026-12-01"));
        assert_eq!(ids(&kb, &s), ["los-angeles-clippers"]);
        assert!(s.unresolved.is_empty());
    }

    #[test]
    fn ambiguous_aliases_need_context() {
        let kb = fixture_kb();
        let idx = AliasIndex::build(&kb).unwrap();
        let d = day("2026-12-01");
        // No context: dropped, reported as unresolved.
        let s = idx.scan(&kb, "Big night in LA", d);
        assert!(s.mentions.is_empty());
        assert_eq!(s.unresolved.len(), 1);
        // Demo Guard plays for the Lakers on that date → "LA" resolves to the Lakers only.
        let s = idx.scan(&kb, "Demo Guard scores 40 in LA", d);
        assert_eq!(ids(&kb, &s), ["demo-guard", "los-angeles-lakers"]);
        let lakers = s
            .mentions
            .iter()
            .find(|m| kb.cards[m.card].id == "los-angeles-lakers")
            .unwrap();
        assert!(lakers.via_context);
        // Before his trade he was a Clipper → "LA" resolves to the Clippers.
        let s = idx.scan(&kb, "Demo Guard scores 40 in LA", day("2024-12-01"));
        assert_eq!(ids(&kb, &s), ["demo-guard", "los-angeles-clippers"]);
        // Both teams are candidates, but the Lakers are related to more mentioned entities.
        let s = idx.scan(
            &kb,
            "Ñandú Pérez y Demo Guard lideran a LA ante los Clippers",
            d,
        );
        let la: Vec<&str> = s
            .mentions
            .iter()
            .filter(|m| m.terms.iter().any(|t| t == "LA"))
            .map(|m| kb.cards[m.card].id.as_str())
            .collect();
        assert_eq!(la, ["los-angeles-lakers"]);
        // With no related entity, a candidate already named is accepted.
        let s = idx.scan(&kb, "The Clippers are back in LA", d);
        assert_eq!(ids(&kb, &s), ["los-angeles-clippers"]);
        assert_eq!(s.mentions[0].count, 2);
        // Acronyms are case-sensitive: Spanish "la" is not "LA".
        let s = idx.scan(&kb, "Demo Guard brilla en la victoria", d);
        assert_eq!(ids(&kb, &s), ["demo-guard"]);
    }

    #[test]
    fn ambiguous_terms_confirm_each_other() {
        let mut all = fixture_kb().cards;
        all.push(card(
            "d/players/demo-wing.md",
            r#"id = "demo-wing"
kind = "player"
name = "Demo Wing"
ambiguous_aliases = ["Wing"]
[[relations]]
kind = "plays_for"
target = "los-angeles-lakers"
since = "2024""#,
        ));
        let kb = Kb::from_cards(all, fixture_kb().kinds);
        let idx = AliasIndex::build(&kb).unwrap();
        let d = day("2026-12-01");
        // No direct anchor, but the two leftover terms are related on the date.
        let s = idx.scan(&kb, "Wing shines again in LA", d);
        assert_eq!(ids(&kb, &s), ["demo-wing", "los-angeles-lakers"]);
        assert!(s.unresolved.is_empty());
        // Two terms naming the same pair of cards confirm nothing.
        let s = idx.scan(&kb, "From Los Angeles to LA", d);
        assert!(s.mentions.is_empty(), "{:?}", s.mentions);
        // Adjacent terms are likely one name without a card; a repeated term is not support.
        let s = idx.scan(&kb, "LA Wing", d);
        assert!(s.mentions.is_empty(), "{:?}", s.mentions);
        let s = idx.scan(&kb, "Wing, Wing and more", d);
        assert!(s.mentions.is_empty(), "{:?}", s.mentions);
    }

    #[test]
    fn team_nickname_is_confirmed_by_the_opposing_team() {
        let mut all = fixture_kb().cards;
        all.push(card(
            "d/teams/demo-wolves.md",
            r#"id = "demo-wolves"
kind = "team"
name = "Demo Wolves"
ambiguous_aliases = ["Wolves"]
conference = "West"
roster_url = "https://example.test/team/wolves""#,
        ));
        let kb = Kb::from_cards(all, fixture_kb().kinds);
        let idx = AliasIndex::build(&kb).unwrap();
        let d = day("2026-12-01");
        // A game headline: the unambiguous team confirms the ambiguous nickname.
        let s = idx.scan(&kb, "Lakers stifle listless Wolves", d);
        assert_eq!(ids(&kb, &s), ["demo-wolves", "los-angeles-lakers"]);
        assert!(s.unresolved.is_empty());
        // Alone it stays unresolved; before a capitalised word it is probably a person or a name.
        let s = idx.scan(&kb, "Wolves win again", d);
        assert!(s.mentions.is_empty(), "{:?}", s.mentions);
        let s = idx.scan(&kb, "Lakers fans love Wolves Johnson", d);
        assert_eq!(ids(&kb, &s), ["los-angeles-lakers"]);
    }

    #[test]
    fn graph_finds_direct_and_two_hop_paths_on_a_date() {
        let kb = fixture_kb();
        let i = |id: &str| kb.index_of(id).unwrap();
        let d = day("2026-12-01");
        let paths: Vec<String> = kb
            .paths(&[i("demo-guard"), i("demo-forward"), i("demo-coach")], d)
            .iter()
            .map(|p| kb.describe_path(p))
            .collect();
        assert!(
            paths.contains(
                &"Demo Guard -plays_for-> Los Angeles Lakers -has_player-> Ñandú Pérez".to_string()
            ),
            "{paths:#?}"
        );
        assert!(
            paths.contains(
                &"Demo Guard -plays_for-> Los Angeles Lakers -coached_by-> Demo Coach".to_string()
            ),
            "{paths:#?}"
        );
        // In 2024 the guard was a Clipper: not a teammate of the forward.
        let old = kb.paths(&[i("demo-guard"), i("demo-forward")], day("2024-12-01"));
        assert!(old.is_empty(), "{old:?}");
    }
}
