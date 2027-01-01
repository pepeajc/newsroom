//! `schedule` sources: a scoreboard JSON (ESPN site API shape) → one item per upcoming game, with the body built
//! from the feed's own fields. Nothing is added or computed beyond formatting what the feed says (zero invention).

use super::Item;
use crate::config::{ReaderTime, Source};
use anyhow::{Context, Result};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// ESPN's game days follow the US Eastern calendar ("the night of the 20th" ends on the 21st in UTC).
const LEAGUE_TZ: &str = "America/New_York";

/// One game as the feed states it: stored with its article (`articles.game_json`) for the JSON export.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Game {
    pub espn_game_id: String,
    /// The league's game day (US Eastern), `YYYY-MM-DD`.
    pub date: String,
    /// `YYYY-MM-DDTHH:MM:SSZ`.
    pub start_time_utc: String,
    pub arena: Option<String>,
    pub city: Option<String>,
    /// `scheduled` or `final`.
    pub status: String,
    pub home: GameTeam,
    pub away: GameTeam,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameTeam {
    /// The feed's `displayName` (e.g. "LA Clippers").
    pub name: String,
    pub abbr: Option<String>,
    pub score: Option<u32>,
    /// The team's top player by ESPN's season `rating` leader (points per game if there is none); absent in
    /// games stored before it was read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leader: Option<Leader>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Leader {
    /// The athlete's full name as the feed gives it.
    pub name: String,
    /// ESPN's composite rating (or points per game), only to compare the two teams' leaders.
    pub value: f64,
    /// The feed category it comes from (`rating` or `pointsPerGame`).
    pub category: String,
}

/// The first leader of `rating`, else of `pointsPerGame`, in a competitor's `leaders`.
fn leader(t: &Value) -> Option<Leader> {
    let cats = t["leaders"].as_array()?;
    ["rating", "pointsPerGame"].iter().find_map(|cat| {
        let c = cats.iter().find(|c| c["name"].as_str() == Some(cat))?;
        let l = &c["leaders"][0];
        let name = l["athlete"]["fullName"]
            .as_str()
            .or_else(|| l["athlete"]["displayName"].as_str())?
            .trim();
        (!name.is_empty()).then(|| Leader {
            name: name.to_string(),
            value: l["value"].as_f64().unwrap_or(0.0),
            category: (*cat).to_string(),
        })
    })
}

fn game(
    id: &str,
    start: Timestamp,
    venue: &Value,
    status: &str,
    home: GameTeam,
    away: GameTeam,
) -> Game {
    let date = start
        .in_tz(LEAGUE_TZ)
        .map(|z| z.date())
        // No tz database: Eastern standard time is close enough for a calendar day of evening games.
        .unwrap_or_else(|_| {
            start
                .to_zoned_datetime(jiff::tz::TimeZone::fixed(jiff::tz::offset(-5)))
                .date()
        });
    let text = |v: &Value| v.as_str().map(str::to_string).filter(|s| !s.is_empty());
    Game {
        espn_game_id: id.to_string(),
        date: date.to_string(),
        start_time_utc: start.strftime("%Y-%m-%dT%H:%M:%SZ").to_string(),
        arena: text(&venue["fullName"]),
        city: text(&venue["address"]["city"]),
        status: status.to_string(),
        home,
        away,
    }
}

fn game_team(t: &Value, score: Option<u32>) -> GameTeam {
    GameTeam {
        name: t["team"]["displayName"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        abbr: t["team"]["abbreviation"]
            .as_str()
            .map(str::to_string)
            .filter(|s| !s.is_empty()),
        score,
        leader: leader(t),
    }
}

/// Games starting within this window after "now" are previewed.
const HORIZON: SignedDuration = SignedDuration::from_hours(72);

/// Scoreboard dates (`YYYYMMDD`) to request. ESPN's days follow the US calendar, so the first day starts 8 h
/// before `now` (the evening still being played there) and four days are asked; `parse` keeps what starts in time.
pub fn dates(now: Timestamp) -> [String; 4] {
    let day = |h: i64| {
        (now + SignedDuration::from_hours(h))
            .strftime("%Y%m%d")
            .to_string()
    };
    [day(-8), day(16), day(40), day(64)]
}

/// Items of one scoreboard document: scheduled (`pre`) games that start between `now` and `now + 72 h`.
pub fn parse(src: &Source, json: &str, now: Timestamp) -> Result<Vec<Item>> {
    let doc: Value = serde_json::from_str(json).context("scoreboard is not valid JSON")?;
    let events = doc["events"].as_array().cloned().unwrap_or_default();
    let mut items = Vec::new();
    for e in &events {
        if e["status"]["type"]["state"].as_str() != Some("pre") {
            continue;
        }
        let Some(start) = e["date"].as_str().and_then(parse_ts) else {
            continue;
        };
        if start < now || start > now + HORIZON {
            continue;
        }
        let comp = &e["competitions"][0];
        let teams = comp["competitors"].as_array().cloned().unwrap_or_default();
        let side = |home: &str| teams.iter().find(|t| t["homeAway"].as_str() == Some(home));
        let (Some(home), Some(away)) = (side("home"), side("away")) else {
            continue;
        };
        let name = |t: &Value| {
            t["team"]["displayName"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        };
        let (home_name, away_name) = (name(home), name(away));
        if home_name.is_empty() || away_name.is_empty() {
            continue;
        }
        let Some(url) = e["links"][0]["href"].as_str() else {
            continue;
        };
        let title = format!("Preview: {away_name} at {home_name}");
        // The editor judges title + summary only: give it the same facts the body carries.
        let zone = src.reader_time.as_ref().map_or("UTC", |rt| &rt.timezone);
        let as_of = now.in_tz(zone)?.strftime("%B %-d, %Y").to_string();
        let when = match &src.reader_time {
            Some(rt) => reader_when(start, rt)?,
            None => feed_when(e, start),
        };
        let text = body(comp, home, away, &home_name, &away_name, &when, &as_of);
        let game = e["id"].as_str().map(|id| {
            game(
                id,
                start,
                &comp["venue"],
                "scheduled",
                game_team(home, None),
                game_team(away, None),
            )
        });
        items.push(Item {
            source: src.name.clone(),
            language: src.language.clone(),
            url: url.to_string(),
            summary: Some(text.clone()),
            published_at: Some(now),
            body_selector: None,
            body: Some(text),
            title,
            game,
        });
    }
    items.truncate(src.max_items);
    Ok(items)
}

fn parse_ts(s: &str) -> Option<Timestamp> {
    // The feed omits seconds: "2026-12-19T23:00Z".
    s.parse()
        .ok()
        .or_else(|| s.replace('Z', ":00Z").parse().ok())
}

fn record_line(team: &Value, name: &str) -> Option<String> {
    let recs = team["records"].as_array()?;
    let get = |ty: &str| {
        recs.iter()
            .find(|r| r["type"].as_str() == Some(ty))
            .and_then(|r| r["summary"].as_str())
    };
    let overall = get("total")?;
    let mut s = format!("{name} come in with a record of {overall}");
    if let Some(h) = get("home") {
        s.push_str(&format!(" ({h} at home"));
        match get("road") {
            Some(r) => s.push_str(&format!(", {r} on the road)")),
            None => s.push(')'),
        }
    } else if let Some(r) = get("road") {
        s.push_str(&format!(" ({r} on the road)"));
    }
    s.push('.');
    Some(s)
}

/// Start of the game in UTC plus the feed's own time text.
fn feed_when(e: &Value, start: Timestamp) -> String {
    let utc = start.strftime("%Y-%m-%d at %H:%M UTC");
    match e["status"]["type"]["detail"].as_str() {
        Some(d) if !d.is_empty() => format!("{utc}. The schedule lists the game as: {d}."),
        _ => format!("{utc}."),
    }
}

/// Start of the game in the readers' time zone, the only time the item states: with two zones in the text the
/// models would pick or mix them. The time has its own sentence: inside the first one the facts model left it out.
fn reader_when(start: Timestamp, rt: &ReaderTime) -> Result<String> {
    let local = start.in_tz(&rt.timezone)?;
    Ok(format!(
        "{}. The game starts at {} ({}).",
        local.strftime("%A, %B %-d, %Y"),
        local.strftime("%H:%M"),
        rt.label
    ))
}

fn body(
    comp: &Value,
    home: &Value,
    away: &Value,
    home_name: &str,
    away_name: &str,
    when: &str,
    as_of: &str,
) -> String {
    let mut p = Vec::new();
    p.push(format!("{away_name} play {home_name} on {when}"));
    if let Some(name) = comp["venue"]["fullName"].as_str() {
        let place = [
            comp["venue"]["address"]["city"].as_str(),
            comp["venue"]["address"]["state"].as_str(),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(", ");
        p.push(if place.is_empty() {
            format!("The game is at {name}.")
        } else {
            format!("The game is at {name} in {place}.")
        });
    }
    let records: Vec<String> = [(away, away_name), (home, home_name)]
        .into_iter()
        .filter_map(|(t, n)| record_line(t, n))
        .collect();
    if !records.is_empty() {
        p.extend(records);
        // The preview comes out up to 72 h ahead and a team may play again before the game. Its own sentence: as
        // "As of ..." inside each record the facts model left the date out.
        p.push(format!("Both records are updated to {as_of}."));
    }
    let channels: Vec<&str> = comp["broadcasts"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|b| b["names"].as_array().into_iter().flatten())
        .filter_map(|n| n.as_str())
        .collect();
    if !channels.is_empty() {
        p.push(format!("Broadcast: {}.", channels.join(", ")));
    }
    p.join("\n\n")
}

// ---------------------------------------------------------------- results (game chronicles)

/// Finished games older than this are not reported any more.
const RESULT_WINDOW: SignedDuration = SignedDuration::from_hours(36);

/// Scoreboard dates for results: the US day that just ended (or is ending) and the one before it.
pub fn result_dates(now: Timestamp) -> [String; 2] {
    let day = |h: i64| {
        (now + SignedDuration::from_hours(h))
            .strftime("%Y%m%d")
            .to_string()
    };
    [day(-8), day(-32)]
}

/// Ids of the finished (`post`) games of a scoreboard that started within the last 36 h.
pub fn finished_ids(json: &str, now: Timestamp) -> Result<Vec<String>> {
    let doc: Value = serde_json::from_str(json).context("scoreboard is not valid JSON")?;
    Ok(doc["events"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["status"]["type"]["state"].as_str() == Some("post"))
        .filter(|e| {
            e["date"]
                .as_str()
                .and_then(parse_ts)
                .is_some_and(|t| t <= now && now - t <= RESULT_WINDOW)
        })
        .filter_map(|e| e["id"].as_str().map(str::to_string))
        .collect())
}

/// `.../scoreboard` → `.../summary?event=<id>`.
pub fn summary_url(scoreboard_url: &str, id: &str) -> String {
    format!(
        "{}/summary?event={id}",
        scoreboard_url.trim_end_matches("/scoreboard")
    )
}

fn stat<'a>(team: &'a Value, name: &str) -> Option<&'a str> {
    team["statistics"]
        .as_array()?
        .iter()
        .find(|s| s["name"].as_str() == Some(name))
        .and_then(|s| s["displayValue"].as_str())
}

/// "33-87" → "33 of 87".
fn of(v: &str) -> String {
    v.replace('-', " of ")
}

/// Two short sentences, shooting and the rest: in one they pass the 200 characters a fact's evidence may have
/// (`facts::MAX_EVIDENCE_CHARS`), and the cut copy was dropped as not literal.
fn team_totals(team: &Value, name: &str) -> Option<Vec<String>> {
    let fg = stat(team, "fieldGoalsMade-fieldGoalsAttempted")?;
    let mut parts = vec![format!(
        "{} field goals ({}%)",
        of(fg),
        stat(team, "fieldGoalPct")?
    )];
    if let (Some(t), Some(p)) = (
        stat(
            team,
            "threePointFieldGoalsMade-threePointFieldGoalsAttempted",
        ),
        stat(team, "threePointFieldGoalPct"),
    ) {
        parts.push(format!("{} three-pointers ({p}%)", of(t)));
    }
    if let (Some(t), Some(p)) = (
        stat(team, "freeThrowsMade-freeThrowsAttempted"),
        stat(team, "freeThrowPct"),
    ) {
        parts.push(format!("{} free throws ({p}%)", of(t)));
    }
    let mut lines = vec![format!("{name} team shooting: {}.", parts.join(", "))];
    parts.clear();
    for (key, label) in [
        ("totalRebounds", "rebounds"),
        ("assists", "assists"),
        ("steals", "steals"),
        ("blocks", "blocks"),
        ("totalTurnovers", "turnovers"),
        ("pointsInPaint", "points in the paint"),
        ("fastBreakPoints", "fast-break points"),
    ] {
        if let Some(v) = stat(team, key) {
            parts.push(format!("{v} {label}"));
        }
    }
    if !parts.is_empty() {
        lines.push(format!("{name} team totals: {}.", parts.join(", ")));
    }
    Some(lines)
}

/// Players that played, most points first: one sentence each, in plain words (no "45/50"-style shorthand).
fn player_lines(players: &Value, team: &str, max: usize) -> Vec<String> {
    let Some(block) = players["statistics"].get(0) else {
        return vec![];
    };
    let keys: Vec<&str> = block["keys"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|k| k.as_str())
        .collect();
    let at = |name: &str| keys.iter().position(|k| *k == name);
    let mut rows: Vec<(i64, String)> = Vec::new();
    for a in block["athletes"].as_array().into_iter().flatten() {
        if a["didNotPlay"].as_bool().unwrap_or(false) {
            continue;
        }
        let stats: Vec<&str> = a["stats"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str())
            .collect();
        let get = |k: &str| at(k).and_then(|i| stats.get(i)).copied();
        let (Some(name), Some(pts)) = (a["athlete"]["displayName"].as_str(), get("points")) else {
            continue;
        };
        let mut parts = vec![format!("{pts} points")];
        for (k, label) in [("rebounds", "rebounds"), ("assists", "assists")] {
            if let Some(v) = get(k) {
                parts.push(format!("{v} {label}"));
            }
        }
        for (k, label) in [("steals", "steals"), ("blocks", "blocks")] {
            if let Some(v) = get(k).filter(|v| v.parse::<u32>().unwrap_or(0) >= 2) {
                parts.push(format!("{v} {label}"));
            }
        }
        for (k, label) in [
            ("fieldGoalsMade-fieldGoalsAttempted", "field goals"),
            (
                "threePointFieldGoalsMade-threePointFieldGoalsAttempted",
                "three-pointers",
            ),
            ("freeThrowsMade-freeThrowsAttempted", "free throws"),
        ] {
            if let Some(v) = get(k) {
                parts.push(format!("{} {label}", of(v)));
            }
        }
        if let Some(m) = get("minutes") {
            parts.push(format!("{m} minutes"));
        }
        rows.push((
            pts.parse().unwrap_or(0),
            format!("{name} ({team}): {}.", parts.join(", ")),
        ));
    }
    rows.sort_by_key(|r| std::cmp::Reverse(r.0));
    rows.into_iter().take(max).map(|r| r.1).collect()
}

/// The item of one finished game from its `/summary` document: score, quarters, team totals and the top scorers of
/// each side, all as the feed states them. `None` when the game is not final or lacks teams or a score.
pub fn parse_result(src: &Source, summary_json: &str, now: Timestamp) -> Result<Option<Item>> {
    let doc: Value = serde_json::from_str(summary_json).context("summary is not valid JSON")?;
    let comp = &doc["header"]["competitions"][0];
    if comp["status"]["type"]["state"].as_str() != Some("post") {
        return Ok(None);
    }
    let Some(id) = doc["header"]["id"].as_str() else {
        return Ok(None);
    };
    let teams = comp["competitors"].as_array().cloned().unwrap_or_default();
    let side = |home: &str| teams.iter().find(|t| t["homeAway"].as_str() == Some(home));
    let (Some(home), Some(away)) = (side("home"), side("away")) else {
        return Ok(None);
    };
    let name = |t: &Value| {
        t["team"]["displayName"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    };
    let score = |t: &Value| t["score"].as_str().and_then(|s| s.parse::<u32>().ok());
    let (home_name, away_name) = (name(home), name(away));
    let (Some(hs), Some(as_)) = (score(home), score(away)) else {
        return Ok(None);
    };
    if home_name.is_empty() || away_name.is_empty() || hs == as_ {
        return Ok(None);
    }
    let ((w, ws), (l, ls)) = if hs > as_ {
        ((&home_name, hs), (&away_name, as_))
    } else {
        ((&away_name, as_), (&home_name, hs))
    };
    let detail = comp["status"]["type"]["detail"].as_str().unwrap_or("Final");
    let date = comp["date"].as_str().and_then(parse_ts);
    let mut p = Vec::new();
    let mut first =
        format!("{w} beat {l} {ws}-{ls} (status: {detail}). {away_name} visited {home_name}.");
    if let Some(d) = date {
        first.push_str(&format!(
            " The game started on {} (UTC).",
            d.strftime("%Y-%m-%d at %H:%M")
        ));
    }
    p.push(first);
    let venue = &doc["gameInfo"]["venue"];
    if let Some(v) = venue["fullName"].as_str() {
        let place = [
            venue["address"]["city"].as_str(),
            venue["address"]["state"].as_str(),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(", ");
        let mut s = format!("The game was played at {v}");
        if !place.is_empty() {
            s.push_str(&format!(" in {place}"));
        }
        if let Some(a) = doc["gameInfo"]["attendance"].as_u64().filter(|a| *a > 0) {
            s.push_str(&format!(", with an attendance of {a}"));
        }
        p.push(s + ".");
    }
    for t in [away, home] {
        let lines: Vec<String> = t["linescores"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|l| l["displayValue"].as_str().map(str::to_string))
            .collect();
        if lines.len() >= 4 {
            let periods: Vec<String> = lines
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    let label = if i < 4 {
                        format!("Q{}", i + 1)
                    } else if lines.len() == 5 {
                        "OT".to_string()
                    } else {
                        format!("OT{}", i - 3)
                    };
                    format!("{label} {v}")
                })
                .collect();
            p.push(format!(
                "Points by period, {}: {}.",
                name(t),
                periods.join(", ")
            ));
        }
        if let Some(r) = t["record"]
            .as_array()
            .and_then(|r| r.iter().find(|x| x["type"].as_str() == Some("total")))
            .and_then(|r| r["displayValue"].as_str())
        {
            p.push(format!("{} are now {r} on the season.", name(t)));
        }
    }
    let box_teams = doc["boxscore"]["teams"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    for t in &box_teams {
        if let Some(lines) = team_totals(t, t["team"]["displayName"].as_str().unwrap_or_default()) {
            p.extend(lines);
        }
    }
    for pl in doc["boxscore"]["players"].as_array().into_iter().flatten() {
        let team = pl["team"]["displayName"].as_str().unwrap_or_default();
        p.extend(player_lines(pl, team, 6));
    }
    let text = p.join("\n\n");
    let game = date.map(|d| {
        game(
            id,
            d,
            venue,
            "final",
            game_team(home, Some(hs)),
            game_team(away, Some(as_)),
        )
    });
    Ok(Some(Item {
        source: src.name.clone(),
        language: src.language.clone(),
        url: format!("https://www.espn.com/nba/boxscore/_/gameId/{id}"),
        title: format!("Final: {w} {ws}, {l} {ls}"),
        summary: Some(text.clone()),
        published_at: Some(now),
        body_selector: None,
        body: Some(text),
        game,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SourceKind;

    fn src() -> Source {
        Source {
            name: "Scoreboard".into(),
            active: true,
            kind: SourceKind::Schedule,
            language: "en".into(),
            url: "https://example.test/scoreboard".into(),
            link_selector: None,
            body_selector: None,
            url_contains: None,
            reader_time: None,
            max_items: 30,
        }
    }

    #[test]
    fn only_upcoming_scheduled_games_become_items_with_a_body_from_the_feed() {
        let json = include_str!("../../tests/fixtures/fetcher/scoreboard.json");
        let first: serde_json::Value = serde_json::from_str(json).unwrap();
        let start = first["events"][0]["date"].as_str().unwrap();
        let now = parse_ts(start).unwrap() - SignedDuration::from_hours(10);
        let items = parse(&src(), json, now).unwrap();
        assert!(!items.is_empty());
        assert!(
            items
                .iter()
                .all(|i| i.url.starts_with("https://www.espn.com/")),
            "finished game must be skipped"
        );
        let it = &items[0];
        assert!(it.title.starts_with("Preview: ") && it.title.contains(" at "));
        let b = it.body.as_deref().unwrap();
        assert!(b.contains("UTC") && b.contains("record of"), "{b}");
        let g = it.game.as_ref().unwrap();
        assert_eq!(g.espn_game_id, first["events"][0]["id"].as_str().unwrap());
        assert_eq!(g.status, "scheduled");
        assert!(g.home.score.is_none() && !g.home.name.is_empty() && !g.away.name.is_empty());
        assert!(
            it.title
                .contains(&format!("{} at {}", g.away.name, g.home.name)),
            "{}",
            it.title
        );
        // After the start nothing is a preview any more.
        let later = parse_ts(start).unwrap() + SignedDuration::from_hours(1);
        assert!(parse(&src(), json, later).unwrap().len() < items.len());
        // 06:30 UTC is still the evening of the previous US day there: that day comes first.
        assert_eq!(
            dates("2026-12-19T06:30:00Z".parse().unwrap()),
            ["20261218", "20261219", "20261220", "20261221"]
        );
    }

    #[test]
    fn reader_time_is_the_only_time_and_moves_the_day() {
        let rt = ReaderTime {
            timezone: "Europe/Madrid".into(),
            label: "Spanish peninsular time".into(),
        };
        let at = |t: &str| reader_when(t.parse().unwrap(), &rt).unwrap();
        assert_eq!(
            at("2026-12-26T01:00:00Z"),
            "Saturday, December 26, 2026. The game starts at 02:00 (Spanish peninsular time)."
        );
        // Between the US and the European clock changes, and in summer time.
        assert!(at("2026-03-10T23:30:00Z").contains("March 11, 2026. The game starts at 00:30"));
        assert!(at("2026-06-05T00:30:00Z").contains("June 5, 2026. The game starts at 02:30"));

        let json = include_str!("../../tests/fixtures/fetcher/scoreboard.json");
        let first: Value = serde_json::from_str(json).unwrap();
        let start = parse_ts(first["events"][0]["date"].as_str().unwrap()).unwrap();
        let mut s = src();
        s.reader_time = Some(rt);
        let items = parse(&s, json, start - SignedDuration::from_hours(10)).unwrap();
        let b = items[0].body.as_deref().unwrap();
        assert!(b.contains("(Spanish peninsular time)."), "{b}");
        let today = (start - SignedDuration::from_hours(10))
            .in_tz("Europe/Madrid")
            .unwrap()
            .strftime("Both records are updated to %B %-d, %Y.")
            .to_string();
        assert!(b.contains(&today), "{b}");
        assert!(
            !b.contains("UTC") && !b.contains("EST") && !b.contains("EDT"),
            "{b}"
        );
    }

    #[test]
    fn finished_game_becomes_a_box_score_item_in_plain_words() {
        let json = include_str!("../../tests/fixtures/fetcher/summary.json");
        let mut src = src();
        src.kind = SourceKind::Results;
        let now: Timestamp = "2026-12-20T06:30:00Z".parse().unwrap();
        let it = parse_result(&src, json, now).unwrap().unwrap();
        assert_eq!(it.title, "Final: Atlanta Hawks 99, Orlando Magic 91");
        assert_eq!(
            it.url,
            "https://www.espn.com/nba/boxscore/_/gameId/401910146"
        );
        let b = it.body.as_deref().unwrap();
        assert!(b.contains("Atlanta Hawks beat Orlando Magic 99-91"), "{b}");
        let g = it.game.as_ref().unwrap();
        assert_eq!(
            (g.espn_game_id.as_str(), g.status.as_str()),
            ("401910146", "final")
        );
        assert_eq!(g.arena.as_deref(), Some("State Farm Arena"));
        let score = |t: &GameTeam| (t.name.clone(), t.score);
        assert_eq!(
            [score(&g.home), score(&g.away)],
            [
                ("Atlanta Hawks".to_string(), Some(99)),
                ("Orlando Magic".to_string(), Some(91))
            ]
        );
        assert!(b.contains("State Farm Arena"), "{b}");
        assert!(
            b.contains("Tristan da Silva (Orlando Magic): 17 points"),
            "{b}"
        );
        assert!(b.contains("5 of 12 field goals"), "{b}");
        assert!(b.contains("33 of 87 field goals (38%)"), "{b}");
        assert!(b.contains("Orlando Magic team shooting: "), "{b}");
        assert!(b.contains("Orlando Magic team totals: "), "{b}");
        // A fact copies its sentence as evidence: a longer one would be cut and dropped as not literal.
        for l in b.lines() {
            let n = l.chars().count();
            assert!(n <= crate::facts::MAX_EVIDENCE_CHARS, "{n} chars: {l}");
        }
        // No "5-12" shorthand: every ratio is spelled "x of y".
        assert!(!b.contains("5-12"), "{b}");
        // Do-not-plays never appear.
        assert!(!b.contains("Jevon Carter"), "{b}");
        assert!(b.chars().count() < 6000, "{}", b.chars().count());
    }

    #[test]
    fn a_team_leader_is_its_rating_leader_else_its_scorer() {
        let t: Value = serde_json::json!({ "leaders": [
            { "name": "pointsPerGame", "leaders": [{ "value": 20.9, "athlete": { "fullName": "Nickeil Alexander-Walker" } }] },
            { "name": "rating", "leaders": [{ "value": 29.85, "athlete": { "displayName": "Dyson Daniels" } }] },
        ]});
        let l = leader(&t).unwrap();
        assert_eq!(
            (l.name.as_str(), l.category.as_str()),
            ("Dyson Daniels", "rating")
        );
        let t: Value = serde_json::json!({ "leaders": [
            { "name": "pointsPerGame", "leaders": [{ "value": 20.9, "athlete": { "fullName": "Nickeil Alexander-Walker" } }] },
        ]});
        assert_eq!(leader(&t).unwrap().category, "pointsPerGame");
        assert!(leader(&Value::Null).is_none());
        // Old stored games have no leader field.
        let g: GameTeam = serde_json::from_str(r#"{"name":"X","abbr":null,"score":null}"#).unwrap();
        assert!(g.leader.is_none());
    }

    #[test]
    fn a_game_is_dated_on_the_us_calendar_day() {
        let team = |n: &str| GameTeam {
            name: n.into(),
            abbr: None,
            score: None,
            leader: None,
        };
        let late: Timestamp = "2026-03-10T01:30:00Z".parse().unwrap();
        let g = game("1", late, &Value::Null, "scheduled", team("H"), team("A"));
        assert_eq!(
            (g.date.as_str(), g.start_time_utc.as_str()),
            ("2026-03-09", "2026-03-10T01:30:00Z")
        );
        assert!(g.arena.is_none() && g.city.is_none());
        let noon: Timestamp = "2026-03-09T17:00:00Z".parse().unwrap();
        assert_eq!(
            game("1", noon, &Value::Null, "final", team("H"), team("A")).date,
            "2026-03-09"
        );
    }

    #[test]
    fn only_recently_finished_games_are_listed() {
        let json = include_str!("../../tests/fixtures/fetcher/scoreboard_final.json");
        let first: Value = serde_json::from_str(json).unwrap();
        let start = parse_ts(first["events"][0]["date"].as_str().unwrap()).unwrap();
        let now = start + SignedDuration::from_hours(6);
        assert!(!finished_ids(json, now).unwrap().is_empty());
        let later = start + SignedDuration::from_hours(40);
        assert!(finished_ids(json, later).unwrap().len() < finished_ids(json, now).unwrap().len());
        assert_eq!(
            result_dates("2026-12-20T06:30:00Z".parse().unwrap()),
            ["20261219", "20261218"]
        );
        assert_eq!(
            summary_url("https://x.test/nba/scoreboard", "7"),
            "https://x.test/nba/summary?event=7"
        );
    }
}
