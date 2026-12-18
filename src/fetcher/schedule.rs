//! `schedule` sources: a scoreboard JSON (ESPN site API shape) → one item per upcoming game, with the body built
//! from the feed's own fields. Nothing is added or computed beyond formatting what the feed says (zero invention).

use super::Item;
use crate::config::Source;
use anyhow::{Context, Result};
use jiff::{SignedDuration, Timestamp};
use serde_json::Value;

/// Games starting within this window after "now" are previewed.
const HORIZON: SignedDuration = SignedDuration::from_hours(48);

/// Scoreboard dates (`YYYYMMDD`) to request. ESPN's days follow the US calendar, so the first day starts 8 h
/// before `now` (the evening still being played there) and three days are asked; `parse` keeps what starts in time.
pub fn dates(now: Timestamp) -> [String; 3] {
    let day = |h: i64| {
        (now + SignedDuration::from_hours(h))
            .strftime("%Y%m%d")
            .to_string()
    };
    [day(-8), day(16), day(40)]
}

/// Items of one scoreboard document: scheduled (`pre`) games that start between `now` and `now + 48 h`.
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
        let text = body(e, comp, home, away, &home_name, &away_name, start);
        items.push(Item {
            source: src.name.clone(),
            language: src.language.clone(),
            url: url.to_string(),
            summary: Some(text.clone()),
            published_at: Some(now),
            body_selector: None,
            body: Some(text),
            title,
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

fn body(
    e: &Value,
    comp: &Value,
    home: &Value,
    away: &Value,
    home_name: &str,
    away_name: &str,
    start: Timestamp,
) -> String {
    let mut p = Vec::new();
    let utc = start.strftime("%Y-%m-%d at %H:%M UTC");
    let detail = e["status"]["type"]["detail"].as_str().unwrap_or_default();
    let mut first = format!("{away_name} play {home_name} on {utc}.");
    if !detail.is_empty() {
        first.push_str(&format!(" The schedule lists the game as: {detail}."));
    }
    p.push(first);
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
    for (t, n) in [(away, away_name), (home, home_name)] {
        if let Some(l) = record_line(t, n) {
            p.push(l);
        }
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
        // After the start nothing is a preview any more.
        let later = parse_ts(start).unwrap() + SignedDuration::from_hours(1);
        assert!(parse(&src(), json, later).unwrap().len() < items.len());
        // 06:30 UTC is still the evening of the previous US day there: that day comes first.
        assert_eq!(
            dates("2026-12-19T06:30:00Z".parse().unwrap()),
            ["20261218", "20261219", "20261220"]
        );
    }
}
