//! `kb check-rosters`: compare the people listed on each team's public roster page with the KB
//! (ADR 009, ADR 012). Area-agnostic: where the names are on the page comes from the area's
//! `[kb.roster_check]`. Compare-only: cards are never edited and no page data is stored; the
//! report goes to `kb/_proposals/<area>/rosters-<date>.md` for a human.

use crate::config::{RosterCheck, RosterList};
use crate::fetcher::Http;
use crate::kb::{self, Kb, Kind};
use anyhow::{Context, Result, anyhow, bail};
use jiff::civil::Date;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use url::Url;

/// Names found on one team page, per configured list (same order as `RosterCheck::lists`).
pub type PageNames = Vec<Result<Vec<String>>>;

/// Reads every configured list from a page. A page-level failure (no JSON) is an `Err`; a list
/// that cannot be read is an `Err` inside the vector, so the other lists still count.
pub fn extract(html: &str, rc: &RosterCheck) -> Result<PageNames> {
    let selector = scraper::Selector::parse(&rc.json_selector)
        .map_err(|e| anyhow!("invalid json_selector: {e}"))?;
    let doc = scraper::Html::parse_document(html);
    let el = doc
        .select(&selector)
        .next()
        .with_context(|| format!("no element matches '{}'", rc.json_selector))?;
    let text: String = el.text().collect();
    let json: serde_json::Value =
        serde_json::from_str(&text).context("page data is not valid JSON")?;
    Ok(rc.lists.iter().map(|l| list_names(&json, l)).collect())
}

fn list_names(json: &serde_json::Value, l: &RosterList) -> Result<Vec<String>> {
    let entries = json
        .pointer(&l.pointer)
        .with_context(|| format!("{}: nothing at '{}'", l.relation, l.pointer))?
        .as_array()
        .with_context(|| format!("{}: '{}' is not an array", l.relation, l.pointer))?;
    let field = |e: &serde_json::Value, k: &str| -> Option<String> {
        match e.get(k)? {
            serde_json::Value::String(s) => Some(s.trim().to_string()),
            serde_json::Value::Null => None,
            v => Some(v.to_string()),
        }
    };
    let mut names = Vec::new();
    for e in entries {
        if !l
            .filter
            .iter()
            .all(|(k, vs)| field(e, k).is_some_and(|f| vs.contains(&f)))
        {
            continue;
        }
        match field(e, &l.name_field) {
            Some(n) if !n.is_empty() => names.push(n),
            _ => bail!("{}: an entry has no '{}'", l.relation, l.name_field),
        }
    }
    Ok(names)
}

/// Differences between the pages and the KB, on one date.
#[derive(Debug, Default)]
pub struct Report {
    /// Teams with a `roster_url`, and how many of them were read.
    pub teams: usize,
    pub teams_read: usize,
    /// relation → names listed on the pages read.
    pub listed: BTreeMap<String, usize>,
    /// Team id → why it (or one of its lists) was not checked.
    pub errors: Vec<(String, String)>,
    /// Listed on `team`, but the card's current `relation` targets are different.
    pub mismatches: Vec<Mismatch>,
    /// (team, relation, listed name): no card has that name.
    pub without_card: Vec<(String, String, String)>,
    /// (team, relation, listed name, candidate card ids).
    pub several_cards: Vec<(String, String, String, Vec<String>)>,
    /// (card id, relation, team): current on the card, but the team's page does not list them.
    pub not_listed: Vec<(String, String, String)>,
}

#[derive(Debug)]
pub struct Mismatch {
    pub card: String,
    pub listed_name: String,
    pub relation: String,
    pub listed_by: String,
    /// The card's current targets for that relation (empty = none).
    pub card_targets: Vec<String>,
}

impl Report {
    pub fn differences(&self) -> usize {
        self.mismatches.len()
            + self.without_card.len()
            + self.several_cards.len()
            + self.not_listed.len()
    }
}

/// Cards that may be the subject of `relation`, by term key of their name, aliases and nicknames.
/// Ambiguous aliases are not used: a page lists full names.
fn name_index(kb: &Kb, relation: &str) -> HashMap<String, BTreeSet<usize>> {
    let subjects: &[Kind] = kb.kinds.get(relation).map_or(&[], |k| k.subject.as_slice());
    let mut index: HashMap<String, BTreeSet<usize>> = HashMap::new();
    for (i, c) in kb.cards.iter().enumerate() {
        if !subjects.is_empty() && !subjects.contains(&c.kind) {
            continue;
        }
        for (term, ambiguous) in c.terms() {
            if !ambiguous {
                index.entry(kb::term_key(term)).or_default().insert(i);
            }
        }
    }
    index
}

/// Current targets of `relation` written on card `i`, valid on `date`.
fn current_targets(kb: &Kb, i: usize, relation: &str, date: Date) -> Vec<String> {
    kb.cards[i]
        .relations
        .iter()
        .filter(|r| r.kind == relation)
        .filter(|r| {
            let span = kb::Span {
                since: r
                    .since
                    .as_deref()
                    .and_then(|d| kb::parse_partial_date(d).ok()),
                until: r
                    .until
                    .as_deref()
                    .and_then(|d| kb::parse_partial_date(d).ok()),
            };
            span.contains(date)
        })
        .map(|r| r.target.clone())
        .collect()
}

/// Compares the pages read (`team card index → names per list`) with the KB on `date`.
pub fn compare(
    kb: &Kb,
    rc: &RosterCheck,
    pages: &[(usize, Result<PageNames>)],
    date: Date,
) -> Report {
    let mut rep = Report {
        teams: pages.len(),
        ..Report::default()
    };
    let indexes: Vec<_> = rc
        .lists
        .iter()
        .map(|l| name_index(kb, &l.relation))
        .collect();
    for (team, names) in pages {
        let team_id = kb.cards[*team].id.clone();
        let lists = match names {
            Ok(l) => l,
            Err(e) => {
                rep.errors.push((team_id, format!("{e:#}")));
                continue;
            }
        };
        rep.teams_read += 1;
        for ((list, names), index) in rc.lists.iter().zip(lists).zip(&indexes) {
            let rel = &list.relation;
            let names = match names {
                Ok(n) => n,
                Err(e) => {
                    rep.errors.push((team_id.clone(), format!("{e:#}")));
                    continue;
                }
            };
            *rep.listed.entry(rel.clone()).or_default() += names.len();
            let mut found = BTreeSet::new();
            for name in names {
                let Some(cards) = index.get(&kb::term_key(name)) else {
                    rep.without_card
                        .push((team_id.clone(), rel.clone(), name.clone()));
                    continue;
                };
                if cards.len() > 1 {
                    let ids = cards.iter().map(|&i| kb.cards[i].id.clone()).collect();
                    rep.several_cards
                        .push((team_id.clone(), rel.clone(), name.clone(), ids));
                    found.extend(cards.iter().copied());
                    continue;
                }
                let card = *cards.first().expect("non-empty set");
                found.insert(card);
                let targets = current_targets(kb, card, rel, date);
                if !targets.contains(&team_id) {
                    rep.mismatches.push(Mismatch {
                        card: kb.cards[card].id.clone(),
                        listed_name: name.clone(),
                        relation: rel.clone(),
                        listed_by: team_id.clone(),
                        card_targets: targets,
                    });
                }
            }
            for (i, c) in kb.cards.iter().enumerate() {
                if !found.contains(&i) && current_targets(kb, i, rel, date).contains(&team_id) {
                    rep.not_listed
                        .push((c.id.clone(), rel.clone(), team_id.clone()));
                }
            }
        }
    }
    rep
}

/// Markdown report for `kb/_proposals/<area>/`.
pub fn render(rep: &Report, area: &str, date: Date) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "# Roster check — {area} — {date}\n");
    let _ = writeln!(
        s,
        "Compare-only (ADR 009, ADR 012): cards were not changed. Fix them by hand, then run \
         `kb validate`.\n"
    );
    let listed: Vec<String> = rep.listed.iter().map(|(r, n)| format!("{n} {r}")).collect();
    let _ = writeln!(
        s,
        "Pages read: {}/{}. Names listed: {}. Differences: {}.",
        rep.teams_read,
        rep.teams,
        if listed.is_empty() {
            "none".into()
        } else {
            listed.join(", ")
        },
        rep.differences()
    );
    let section = |s: &mut String, title: &str, lines: Vec<String>| {
        if !lines.is_empty() {
            let _ = writeln!(s, "\n## {title} ({})\n", lines.len());
            for l in lines {
                let _ = writeln!(s, "- {l}");
            }
        }
    };
    section(
        &mut s,
        "Not checked",
        rep.errors
            .iter()
            .map(|(t, e)| format!("{t}: {e}"))
            .collect(),
    );
    section(
        &mut s,
        "Listed by a team the card does not have",
        rep.mismatches
            .iter()
            .map(|m| {
                format!(
                    "{} (\"{}\"): listed by {}; card {} → {}",
                    m.card,
                    m.listed_name,
                    m.listed_by,
                    m.relation,
                    if m.card_targets.is_empty() {
                        "none".into()
                    } else {
                        m.card_targets.join(", ")
                    }
                )
            })
            .collect(),
    );
    section(
        &mut s,
        "Listed, no card",
        rep.without_card
            .iter()
            .map(|(t, r, n)| format!("{t} {r}: \"{n}\""))
            .collect(),
    );
    section(
        &mut s,
        "Listed, several cards share the name",
        rep.several_cards
            .iter()
            .map(|(t, r, n, ids)| format!("{t} {r}: \"{n}\" → {}", ids.join(" | ")))
            .collect(),
    );
    section(
        &mut s,
        "Current on the card, not listed by the team",
        rep.not_listed
            .iter()
            .map(|(c, r, t)| format!("{c}: card {r} → {t}"))
            .collect(),
    );
    if rep.differences() == 0 && rep.errors.is_empty() {
        let _ = writeln!(s, "\nNo differences.");
    }
    s
}

/// Fetches every team page (robots.txt and per-host rate limit through `http`).
pub async fn fetch_pages(
    kb: &Kb,
    rc: &RosterCheck,
    http: &Http,
) -> Vec<(usize, Result<PageNames>)> {
    let teams: Vec<(usize, &str)> = kb
        .cards
        .iter()
        .enumerate()
        .filter(|(_, c)| c.kind == Kind::Team)
        .filter_map(|(i, c)| c.roster_url.as_deref().map(|u| (i, u)))
        .collect();
    let tasks = teams.into_iter().map(|(i, url)| async move {
        let names = async {
            let host = Url::parse(url)
                .with_context(|| format!("invalid roster_url '{url}'"))?
                .host_str()
                .unwrap_or_default()
                .to_string();
            if !rc.allowed_hosts.contains(&host) {
                bail!("host '{host}' is not in kb.roster_check.allowed_hosts (ADR 009)");
            }
            let html = http.get_text(url).await?;
            extract(&html, rc)
        }
        .await;
        (i, names)
    });
    futures::future::join_all(tasks).await
}

/// Runs the check for one area and writes the report. Returns its path.
pub async fn run(
    root: &Path,
    area: &str,
    rc: &RosterCheck,
    http: &Http,
    date: Date,
) -> Result<PathBuf> {
    let kb = Kb::load(root, area)?;
    let pages = fetch_pages(&kb, rc, http).await;
    if pages.is_empty() {
        bail!("no team card in area '{area}' has a roster_url");
    }
    let rep = compare(&kb, rc, &pages, date);
    let dir = root.join("kb").join("_proposals").join(area);
    fs::create_dir_all(&dir)?;
    let out = dir.join(format!("rosters-{date}.md"));
    fs::write(&out, render(&rep, area, date))
        .with_context(|| format!("cannot write {}", out.display()))?;
    println!(
        "{}/{} pages read, {} differences ({} team mismatches, {} without card, {} ambiguous, \
         {} not listed), {} not checked; report: {}",
        rep.teams_read,
        rep.teams,
        rep.differences(),
        rep.mismatches.len(),
        rep.without_card.len(),
        rep.several_cards.len(),
        rep.not_listed.len(),
        rep.errors.len(),
        out.display()
    );
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Scraping;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const PAGE: &str = include_str!("../tests/fixtures/kb/roster_page.html");

    fn rc() -> RosterCheck {
        toml::from_str(
            r#"
allowed_hosts = ["127.0.0.1"]
json_selector = "script#__NEXT_DATA__"
[[lists]]
relation = "plays_for"
pointer = "/props/pageProps/team/roster"
name_field = "PLAYER"
[[lists]]
relation = "coaches"
pointer = "/props/pageProps/team/coaches"
name_field = "COACH_NAME"
filter = { COACH_TYPE = ["Head Coach", "Interim Head Coach"] }
"#,
        )
        .unwrap()
    }

    fn demo_kb() -> Kb {
        Kb::load_from(
            Path::new("kb/relations.toml"),
            &[PathBuf::from("tests/fixtures/kb/demo")],
        )
        .unwrap()
    }

    fn day() -> Date {
        "2026-12-08".parse().unwrap()
    }

    #[test]
    fn extracts_lists_with_filter() {
        let names = extract(PAGE, &rc()).unwrap();
        assert_eq!(
            names[0].as_ref().unwrap(),
            &["Démo Guard", "Demo Center", "Fresh Rookie"]
        );
        assert_eq!(names[1].as_ref().unwrap(), &["Demo Coach", "Stand In"]);
        assert!(extract("<html></html>", &rc()).is_err());
    }

    #[test]
    fn a_broken_list_does_not_hide_the_others() {
        let mut rc = rc();
        rc.lists[1].pointer = "/props/missing".into();
        let names = extract(PAGE, &rc).unwrap();
        assert!(names[0].is_ok());
        assert!(format!("{:#}", names[1].as_ref().unwrap_err()).contains("nothing at"));
    }

    #[test]
    fn compare_reports_every_kind_of_difference() {
        let kb = demo_kb();
        let lakers = kb.index_of("los-angeles-lakers").unwrap();
        let clippers = kb.index_of("los-angeles-clippers").unwrap();
        let pages = vec![
            (lakers, extract(PAGE, &rc())),
            (clippers, Err(anyhow!("HTTP 503"))),
        ];
        let rep = compare(&kb, &rc(), &pages, day());
        assert_eq!((rep.teams, rep.teams_read), (2, 1));
        assert_eq!(rep.errors.len(), 1);
        // Demo Guard is a Laker (accents folded); Demo Center is a Clipper on the card.
        assert_eq!(rep.mismatches.len(), 1, "{rep:?}");
        let m = &rep.mismatches[0];
        assert_eq!(m.card, "demo-center");
        assert_eq!(m.card_targets, ["los-angeles-clippers"]);
        // The interim head coach passes the filter but has no card.
        let without: Vec<(&str, &str)> = rep
            .without_card
            .iter()
            .map(|(_, r, n)| (r.as_str(), n.as_str()))
            .collect();
        assert_eq!(
            without,
            [("plays_for", "Fresh Rookie"), ("coaches", "Stand In")]
        );
        // Demo Forward plays for the Lakers on the card but the page does not list them.
        let not_listed: Vec<&str> = rep.not_listed.iter().map(|x| x.0.as_str()).collect();
        assert_eq!(not_listed, ["demo-forward"]);
        let text = render(&rep, "demo", day());
        assert!(text.contains("demo-center (\"Demo Center\"): listed by los-angeles-lakers"));
        assert!(text.contains("## Not checked (1)"));
        // Before Demo Guard joined the Lakers (2025-02-06) the card disagrees with the page.
        let early = compare(&kb, &rc(), &pages, "2025-01-01".parse().unwrap());
        assert!(early.mismatches.iter().any(|m| m.card == "demo-guard"));
    }

    #[tokio::test]
    async fn fetches_pages_and_refuses_other_hosts() {
        let server = MockServer::start().await;
        for (p, body) in [("/robots.txt", ""), ("/team/lakers", PAGE)] {
            Mock::given(method("GET"))
                .and(path(p))
                .respond_with(ResponseTemplate::new(200).set_body_string(body))
                .mount(&server)
                .await;
        }
        let mut kb = demo_kb();
        let lakers = kb.index_of("los-angeles-lakers").unwrap();
        kb.cards[lakers].roster_url = Some(format!("{}/team/lakers", server.uri()));
        let http = Http::new(&Scraping {
            user_agent: "TestBot/1.0".into(),
            delay_between_requests_ms: 0,
            respect_robots_txt: true,
        })
        .unwrap();
        let pages = fetch_pages(&kb, &rc(), &http).await;
        assert_eq!(pages.len(), 2);
        for (i, r) in &pages {
            if *i == lakers {
                assert_eq!(r.as_ref().unwrap()[0].as_ref().unwrap().len(), 3);
            } else {
                // The demo Clippers card points to example.test, not an allowed host.
                let e = format!("{:#}", r.as_ref().unwrap_err());
                assert!(e.contains("not in kb.roster_check.allowed_hosts"), "{e}");
            }
        }
    }
}
