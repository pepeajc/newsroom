//! Videos from the area's official YouTube channels for its stories (ADR 033).
//!
//! Every run reads the latest uploads of each `[youtube] channels` entry (Data API `playlistItems`, 1 quota unit
//! per channel) into `videos`, then matches them to the stories drafted in the last `window_days` by KB entities
//! in the titles: a shared person, or both teams of a game. Only public, embeddable videos that play in
//! the readers' country (`region`) are linked (`story_videos`), and the videos embedded in articles are checked too; `Db::story_media` then serves them with the source pages' own media. Stories of
//! `search_piece_types` that still have no post on X or video get one Data API search each (100 units), within
//! `search_budget` per run, keeping only results from the configured channels.
//!
//! youtube.com's robots.txt disallows `/feeds/videos.xml`, so the channel RSS feeds are not used. The API key
//! (`YOUTUBE_API_KEY`, in `env.local`) travels in the query string: no URL of this module is ever logged.

use crate::config::{Area, Config, YouTubeSettings};
use crate::db::{Db, Video};
use crate::dedup::Entities;
use crate::fetcher::extract::{MediaKind, youtube_video_id};
use crate::fetcher::schedule::Game;
use crate::kb::{Kb, Tagger};
use anyhow::{Context, Result, anyhow, bail};
use jiff::civil::Date;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

/// Environment variable with the Data API key.
pub const KEY_VAR: &str = "YOUTUBE_API_KEY";
const API: &str = "https://www.googleapis.com/youtube/v3";
/// Uploads read per channel and run (the API's page size).
const UPLOADS_PER_CHANNEL: usize = 50;
/// Person names a search asks for, at most.
const SEARCH_NAMES: usize = 2;

/// What one run of the stage did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub channels: usize,
    pub channels_failed: usize,
    pub uploads: usize,
    pub stories: usize,
    pub linked: usize,
    /// Earlier links removed because the readers cannot play the video.
    pub unlinked: usize,
    pub searches: usize,
}

/// Minimal Data API v3 client. Errors carry the status and the API's message, never the URL (it holds the key).
pub struct Api {
    client: reqwest::Client,
    base: String,
    key: String,
}

impl Api {
    pub fn new(user_agent: &str, key: String) -> Result<Self> {
        Self::with_base(user_agent, key, API)
    }

    fn with_base(user_agent: &str, key: String, base: &str) -> Result<Self> {
        let client = reqwest::Client::builder()
            .user_agent(user_agent)
            .timeout(Duration::from_secs(30))
            .build()
            .context("cannot build HTTP client")?;
        Ok(Self {
            client,
            base: base.trim_end_matches('/').to_string(),
            key,
        })
    }

    async fn get(&self, endpoint: &str, params: &[(&str, &str)]) -> Result<serde_json::Value> {
        let mut url = url::Url::parse(&format!("{}/{endpoint}", self.base))
            .map_err(|e| anyhow!("YouTube {endpoint}: bad base URL: {e}"))?;
        url.query_pairs_mut()
            .extend_pairs(params)
            .append_pair("key", &self.key);
        let resp = self
            .client
            .get(url)
            .send()
            .await
            .map_err(|e| anyhow!("YouTube {endpoint}: {}", e.without_url()))?;
        let status = resp.status();
        let body = resp
            .text()
            .await
            .map_err(|e| anyhow!("YouTube {endpoint}: {}", e.without_url()))?;
        let json: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
        if !status.is_success() {
            let msg = json["error"]["message"].as_str().unwrap_or("no message");
            bail!("YouTube {endpoint}: HTTP {status}: {msg}");
        }
        Ok(json)
    }

    /// Latest public uploads of a channel (`UC…` → its uploads playlist `UU…`).
    pub async fn uploads(&self, channel: &str) -> Result<Vec<Video>> {
        let playlist = format!("UU{}", channel.strip_prefix("UC").unwrap_or(channel));
        let max = UPLOADS_PER_CHANNEL.to_string();
        let v = self
            .get(
                "playlistItems",
                &[
                    ("part", "snippet,status"),
                    ("playlistId", &playlist),
                    ("maxResults", &max),
                ],
            )
            .await?;
        Ok(parse_uploads(&v))
    }

    /// Which of `ids` the readers in `region` can play on another site: public, embeddable and not blocked in
    /// that country (absent ids, deleted or private, are not).
    pub async fn playable(&self, ids: &[String], region: &str) -> Result<HashMap<String, bool>> {
        let mut out: HashMap<String, bool> = ids.iter().map(|id| (id.clone(), false)).collect();
        for chunk in ids.chunks(50) {
            let v = self
                .get(
                    "videos",
                    &[("part", "status,contentDetails"), ("id", &chunk.join(","))],
                )
                .await?;
            for it in v["items"].as_array().into_iter().flatten() {
                if let Some(id) = it["id"].as_str() {
                    let ok = it["status"]["embeddable"].as_bool() == Some(true)
                        && it["status"]["privacyStatus"].as_str() == Some("public")
                        && plays_in(&it["contentDetails"]["regionRestriction"], region);
                    out.insert(id.to_string(), ok);
                }
            }
        }
        Ok(out)
    }

    /// Videos matching `query` published after `after` (RFC 3339), only from `channels`.
    pub async fn search(
        &self,
        query: &str,
        after: &str,
        channels: &HashSet<&str>,
        region: &str,
    ) -> Result<Vec<Video>> {
        let v = self
            .get(
                "search",
                &[
                    ("part", "snippet"),
                    ("type", "video"),
                    ("q", query),
                    ("publishedAfter", after),
                    ("regionCode", region),
                    ("videoEmbeddable", "true"),
                    ("maxResults", "25"),
                ],
            )
            .await?;
        Ok(parse_search(&v, channels))
    }
}

/// Whether a `contentDetails.regionRestriction` lets `region` play the video: it has either an `allowed` list
/// (only those countries) or a `blocked` one; none = everywhere.
fn plays_in(restriction: &serde_json::Value, region: &str) -> bool {
    let lists = |key: &str| {
        restriction[key]
            .as_array()
            .map(|a| a.iter().any(|c| c.as_str() == Some(region)))
    };
    lists("allowed").unwrap_or(true) && !lists("blocked").unwrap_or(false)
}

fn parse_uploads(v: &serde_json::Value) -> Vec<Video> {
    v["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|it| it["status"]["privacyStatus"].as_str() == Some("public"))
        .filter_map(|it| {
            let s = &it["snippet"];
            Some(Video {
                id: s["resourceId"]["videoId"].as_str()?.to_string(),
                channel_id: s["channelId"].as_str()?.to_string(),
                channel_title: s["channelTitle"].as_str().map(String::from),
                title: s["title"].as_str()?.trim().to_string(),
                published_at: s["publishedAt"].as_str()?.to_string(),
            })
        })
        .collect()
}

fn parse_search(v: &serde_json::Value, channels: &HashSet<&str>) -> Vec<Video> {
    v["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|it| {
            let s = &it["snippet"];
            let channel = s["channelId"].as_str()?;
            if !channels.contains(channel) {
                return None;
            }
            Some(Video {
                id: it["id"]["videoId"].as_str()?.to_string(),
                channel_id: channel.to_string(),
                channel_title: s["channelTitle"].as_str().map(unescape),
                // search.list escapes HTML in titles (playlistItems does not).
                title: unescape(s["title"].as_str()?.trim()),
                published_at: s["publishedAt"].as_str()?.to_string(),
            })
        })
        .collect()
}

fn unescape(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// How well a video fits a story: `None` unless they share both teams (the game) or a person (player, coach,
/// executive) plus one more entity (another person or a team). One shared star alone is not enough: a LeBron
/// short does not illustrate a story that only names LeBron in passing. Persons weigh double.
pub fn score(story: &Entities, video: &Entities) -> Option<usize> {
    let teams = story.teams.intersection(&video.teams).count();
    let persons = story
        .all
        .intersection(&video.all)
        .filter(|c| !story.teams.contains(c) && !video.teams.contains(c))
        .count();
    ((persons >= 1 && persons + teams >= 2) || teams >= 2).then_some(2 * persons + teams)
}

/// The entities of a video for the story of a finished game: a team's own channel usually names only the rival
/// ("… vs. Miami Heat"), so when the title names a team of the game, the channel's team counts as named too.
fn with_channel_team(story: &Entities, mut video: Entities, channel: &Entities) -> Entities {
    if story.teams.intersection(&video.teams).next().is_some() {
        video.teams.extend(&channel.teams);
        video.all.extend(&channel.teams);
    }
    video
}

/// Order of two equally scored videos, lowest first: a preferred title, then the fewest people the story does not
/// name (the game's highlights before one player's), then the earliest.
fn tie_break(
    story: &Entities,
    video: &Entities,
    v: &Video,
    prefer: &[String],
) -> (bool, usize, String) {
    let title = v.title.to_lowercase();
    let preferred = prefer.iter().any(|p| title.contains(&p.to_lowercase()));
    let others = video
        .all
        .iter()
        .filter(|c| !video.teams.contains(c) && !story.all.contains(c))
        .count();
    (!preferred, others, v.published_at.clone())
}

/// Start (RFC 3339, UTC) of the finished game the story reports, if it is one.
fn finished_game_start(db: &Db, story_id: i64) -> Result<Option<String>> {
    Ok(db
        .story_games(story_id)?
        .iter()
        .filter_map(|(_, json)| serde_json::from_str::<Game>(json).ok())
        .rfind(|g| g.status == "final")
        .map(|g| g.start_time_utc))
}

/// The publication window a story's videos must fall in: `[day - window_days, day + 2)` as RFC 3339 bounds.
fn window(day: Date, window_days: u32) -> Result<(String, String)> {
    let from = day.checked_sub(jiff::Span::new().days(i64::from(window_days)))?;
    let to = day.checked_add(jiff::Span::new().days(2))?;
    Ok((format!("{from}T00:00:00Z"), format!("{to}T00:00:00Z")))
}

/// Draft day (`output/<area>/<day>/…`) of every story drafted since `since`, newest day kept, with one writer.
fn recent_stories(db: &Db, area: &str, since: Date) -> Result<Vec<(i64, Date, String)>> {
    let mut out: HashMap<i64, (Date, String)> = HashMap::new();
    for row in db.drafts_of_area(area, false)? {
        let Some(day) = row
            .file_path
            .split('/')
            .nth(2)
            .and_then(|d| d.parse::<Date>().ok())
        else {
            continue;
        };
        if day < since {
            continue;
        }
        let e = out
            .entry(row.story_id)
            .or_insert((day, row.writer_id.clone()));
        if day > e.0 {
            *e = (day, row.writer_id);
        }
    }
    let mut v: Vec<_> = out.into_iter().map(|(id, (d, w))| (id, d, w)).collect();
    v.sort();
    Ok(v)
}

/// Links up to `max_per_story` new playable videos to one story; returns how many it linked.
async fn match_story(
    api: &Api,
    db: &Db,
    tagger: &Tagger,
    area: &str,
    yt: &YouTubeSettings,
    story_id: i64,
    day: Date,
) -> Result<usize> {
    let linked = db.story_video_ids(story_id)?;
    if linked.len() >= yt.max_per_story {
        return Ok(0);
    }
    let story = tagger.entities(&db.story_titles(story_id)?.join("\n"), day);
    if story.all.is_empty() {
        return Ok(0);
    }
    let (from, to) = window(day, yt.window_days)?;
    let game_start = finished_game_start(db, story_id)?;
    let mut candidates: Vec<_> = db
        .videos_between(area, &from, &to)?
        .into_iter()
        .filter(|v| !linked.contains(&v.id))
        // The report of a game never carries a video from before it (a shootaround, an earlier meeting).
        .filter(|v| game_start.as_ref().is_none_or(|s| v.published_at >= *s))
        .filter_map(|v| {
            let date = v.published_at.get(..10)?.parse::<Date>().ok()?;
            let mut video = tagger.entities(&v.title, date);
            if game_start.is_some() {
                let channel = tagger.entities(v.channel_title.as_deref().unwrap_or(""), date);
                video = with_channel_team(&story, video, &channel);
            }
            let s = score(&story, &video)?;
            Some((s, tie_break(&story, &video, &v, &yt.prefer_titles), v))
        })
        .collect();
    candidates.sort_by(|(a, ta, _), (b, tb, _)| b.cmp(a).then_with(|| ta.cmp(tb)));
    let ids: Vec<String> = candidates.iter().map(|(_, _, v)| v.id.clone()).collect();
    let playable = check(api, db, &ids, &yt.region).await?;
    let mut n = 0;
    for (s, _, v) in candidates {
        if linked.len() + n >= yt.max_per_story {
            break;
        }
        if playable.get(&v.id) == Some(&true) {
            db.link_story_video(story_id, &v.id, s)?;
            n += 1;
        }
    }
    Ok(n)
}

/// Asks whether the readers can play `ids` and stores the answers. Always asked again, never cached: it costs 1
/// unit per 50 ids and the owner can change the countries after the upload.
async fn check(api: &Api, db: &Db, ids: &[String], region: &str) -> Result<HashMap<String, bool>> {
    let answers = api.playable(ids, region).await?;
    for (id, ok) in &answers {
        db.record_video_check(id, *ok)?;
    }
    Ok(answers)
}

/// Checks the videos the stories already have (matched before, or embedded in their articles) and removes the
/// matched ones the readers cannot play, so the story can get another. Returns how many it removed.
async fn recheck(
    api: &Api,
    db: &Db,
    stories: &[(i64, Date, String)],
    region: &str,
) -> Result<usize> {
    let mut ids = HashSet::new();
    for (story_id, _, _) in stories {
        for m in db.story_media_all(*story_id)? {
            if m.kind == MediaKind::YouTube {
                ids.extend(youtube_video_id(&m.url));
            }
        }
    }
    let ids: Vec<String> = ids.into_iter().collect();
    let playable = check(api, db, &ids, region).await?;
    let mut removed = 0;
    for (story_id, _, _) in stories {
        for id in db.story_video_ids(*story_id)? {
            if playable.get(&id) == Some(&false) && db.unlink_story_video(*story_id, &id)? {
                removed += 1;
            }
        }
    }
    Ok(removed)
}

/// The stage: uploads → matches → budgeted searches. `Ok(None)` when the area has no `[youtube]` or the key is
/// missing (the stage is then skipped, not failed).
pub fn run(cfg: &Config, area: &Area, db: &Db, today: Date) -> Result<Option<Report>> {
    let Some(yt) = &area.settings.youtube else {
        return Ok(None);
    };
    let Some(key) = std::env::var(KEY_VAR).ok().filter(|k| !k.trim().is_empty()) else {
        return Ok(None);
    };
    let api = Api::new(&cfg.global.scraping.user_agent, key)?;
    let tagger = Tagger::new(Kb::load(&cfg.root, area.id())?)?;
    tokio::runtime::Runtime::new()?
        .block_on(run_with(&api, area, db, &tagger, yt, today))
        .map(Some)
}

async fn run_with(
    api: &Api,
    area: &Area,
    db: &Db,
    tagger: &Tagger,
    yt: &YouTubeSettings,
    today: Date,
) -> Result<Report> {
    let mut report = Report {
        channels: yt.channels.len(),
        ..Report::default()
    };
    for channel in &yt.channels {
        match api.uploads(channel).await {
            Ok(videos) => report.uploads += db.upsert_videos(area.id(), &videos)?,
            Err(e) => {
                report.channels_failed += 1;
                eprintln!("[warn] YouTube channel {channel}: {e:#}");
            }
        }
    }
    if report.channels_failed == report.channels && report.channels > 0 {
        bail!("no YouTube channel could be read (key, quota or network)");
    }
    let since = today.checked_sub(jiff::Span::new().days(i64::from(yt.window_days)))?;
    let stories = recent_stories(db, area.id(), since)?;
    report.stories = stories.len();
    report.unlinked = recheck(api, db, &stories, &yt.region).await?;
    for (story_id, day, _) in &stories {
        report.linked += match_story(api, db, tagger, area.id(), yt, *story_id, *day).await?;
    }
    let channels: HashSet<&str> = yt.channels.iter().map(String::as_str).collect();
    for (story_id, day, writer) in &stories {
        if report.searches >= yt.search_budget {
            break;
        }
        let piece = crate::deliver::piece(area, db, *story_id, writer)?;
        if !piece.is_some_and(|p| yt.search_piece_types.contains(&p.piece_type))
            || db.video_searched(*story_id)?
        {
            continue;
        }
        let has_embed = db
            .story_media(*story_id)?
            .iter()
            .any(|m| matches!(m.kind, MediaKind::YouTube | MediaKind::Tweet));
        if has_embed {
            continue;
        }
        let ents = tagger.entities(&db.story_titles(*story_id)?.join("\n"), *day);
        let mut names: Vec<&str> = ents
            .all
            .iter()
            .filter(|c| !ents.teams.contains(c))
            .map(|&c| tagger.kb.cards[c].name.as_str())
            .collect();
        names.sort();
        names.truncate(SEARCH_NAMES);
        if names.is_empty() {
            continue; // a team-only story would match any of the team's clips
        }
        let (from, _) = window(*day, yt.window_days)?;
        report.searches += 1;
        match api
            .search(&names.join(" "), &from, &channels, &yt.region)
            .await
        {
            Ok(found) => {
                db.upsert_videos(area.id(), &found)?;
                db.record_video_search(*story_id, found.len())?;
                report.linked +=
                    match_story(api, db, tagger, area.id(), yt, *story_id, *day).await?;
            }
            Err(e) => eprintln!("[warn] YouTube search for story {story_id}: {e:#}"),
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn ents(all: &[usize], teams: &[usize]) -> Entities {
        Entities {
            all: all.iter().copied().collect(),
            teams: teams.iter().copied().collect(),
        }
    }

    #[test]
    fn a_video_fits_by_a_person_and_one_more_entity_or_both_teams() {
        // story: players 1 and 2 of team 10
        let story = ents(&[1, 2, 10], &[10]);
        // the player alone: a clip of a star, not of this story
        assert_eq!(score(&story, &ents(&[1, 11], &[11])), None);
        assert_eq!(score(&story, &ents(&[1, 10], &[10])), Some(3));
        assert_eq!(score(&story, &ents(&[1, 2], &[])), Some(4));
        // only the team: any clip of the team, not this story
        assert_eq!(score(&story, &ents(&[3, 10], &[10])), None);
        // a game: both teams
        let game = ents(&[10, 11], &[10, 11]);
        assert_eq!(score(&game, &ents(&[10, 11], &[10, 11])), Some(2));
        assert_eq!(score(&game, &ents(&[10, 12], &[10, 12])), None);
    }

    #[test]
    fn the_channel_team_counts_only_when_the_title_names_the_rival() {
        let game = ents(&[10, 11], &[10, 11]);
        let channel = ents(&[10], &[10]);
        // "Player 3 vs. team 11" on team 10's channel
        let v = with_channel_team(&game, ents(&[3, 11], &[11]), &channel);
        assert_eq!(score(&game, &v), Some(2));
        // "Player 3 at practice" on the same channel: not of this game
        let v = with_channel_team(&game, ents(&[3], &[]), &channel);
        assert_eq!(score(&game, &v), None);
        // a third team's channel adds nothing
        let v = with_channel_team(&game, ents(&[11], &[11]), &ents(&[12], &[12]));
        assert_eq!(score(&game, &v), None);
    }

    #[test]
    fn ties_go_to_the_game_highlights() {
        let game = ents(&[10, 11], &[10, 11]);
        let video = |title: &str, at: &str| Video {
            id: "x".into(),
            channel_id: "UCx".into(),
            channel_title: None,
            title: title.into(),
            published_at: at.into(),
        };
        let prefer = ["highlights".to_string()];
        let team = ents(&[10, 11], &[10, 11]);
        let player = ents(&[3, 10, 11], &[10, 11]);
        let press = tie_break(&game, &team, &video("Press conference", "1"), &prefer);
        let one = tie_break(&game, &player, &video("Player 3 Highlights", "2"), &prefer);
        let full = tie_break(&game, &team, &video("FULL GAME HIGHLIGHTS", "3"), &prefer);
        assert!(full < one && one < press);
    }

    #[test]
    fn window_runs_from_days_before_to_the_day_after() {
        let (from, to) = window("2026-12-23".parse().unwrap(), 2).unwrap();
        assert_eq!(from, "2026-12-21T00:00:00Z");
        assert_eq!(to, "2026-12-25T00:00:00Z");
    }

    #[test]
    fn uploads_keep_public_videos_and_search_keeps_listed_channels() {
        let up = serde_json::json!({"items": [
            {"snippet": {"resourceId": {"videoId": "a1"}, "channelId": "UCx", "channelTitle": "NBA",
                         "title": " PISTONS at THUNDER | FULL GAME HIGHLIGHTS ", "publishedAt": "2026-12-23T03:52:44Z"},
             "status": {"privacyStatus": "public"}},
            {"snippet": {"resourceId": {"videoId": "a2"}, "channelId": "UCx", "title": "Private video",
                         "publishedAt": "2026-12-23T03:00:00Z"},
             "status": {"privacyStatus": "private"}}
        ]});
        let v = parse_uploads(&up);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].title, "PISTONS at THUNDER | FULL GAME HIGHLIGHTS");
        assert_eq!(v[0].channel_title.as_deref(), Some("NBA"));
        let found = serde_json::json!({"items": [
            {"id": {"videoId": "b1"}, "snippet": {"channelId": "UCx", "channelTitle": "NBA",
              "title": "Flagg&#39;s block &amp; slam", "publishedAt": "2026-12-23T04:25:40Z"}},
            {"id": {"videoId": "b2"}, "snippet": {"channelId": "UCfan", "channelTitle": "Fan",
              "title": "Flagg reaction", "publishedAt": "2026-12-23T05:00:00Z"}}
        ]});
        let v = parse_search(&found, &HashSet::from(["UCx"]));
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].title, "Flagg's block & slam");
    }

    #[tokio::test]
    async fn api_errors_never_carry_the_key() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/playlistItems"))
            .and(query_param("playlistId", "UUabc"))
            .respond_with(
                ResponseTemplate::new(403)
                    .set_body_json(serde_json::json!({"error": {"message": "quotaExceeded"}})),
            )
            .mount(&server)
            .await;
        let api = Api::with_base("test", "SECRET-KEY".into(), &server.uri()).unwrap();
        let err = format!("{:#}", api.uploads("UCabc").await.unwrap_err());
        assert!(
            err.contains("403") && err.contains("quotaExceeded"),
            "{err}"
        );
        assert!(!err.contains("SECRET-KEY"), "{err}");
        // A network error (nothing listening) neither.
        let api = Api::with_base("test", "SECRET-KEY".into(), "http://127.0.0.1:9").unwrap();
        let err = format!("{:#}", api.uploads("UCabc").await.unwrap_err());
        assert!(!err.contains("SECRET-KEY"), "{err}");
    }

    fn status(id: &str, embeddable: bool, restriction: serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "id": id,
            "status": {"embeddable": embeddable, "privacyStatus": "public"},
            "contentDetails": {"regionRestriction": restriction}
        })
    }

    #[test]
    fn region_restriction_allows_or_blocks_countries() {
        use serde_json::json;
        assert!(plays_in(&json!(null), "ES"));
        assert!(plays_in(&json!({"blocked": ["CN", "TW"]}), "ES"));
        assert!(!plays_in(&json!({"blocked": ["CN", "ES"]}), "ES"));
        assert!(plays_in(&json!({"allowed": ["ES", "US"]}), "ES"));
        // The NBA channel's full-game highlights: a list of countries without Spain.
        assert!(!plays_in(&json!({"allowed": ["AR", "US"]}), "ES"));
        // An empty `allowed` list means blocked everywhere.
        assert!(!plays_in(&json!({"allowed": []}), "ES"));
    }

    #[tokio::test]
    async fn playable_needs_embeddable_public_and_the_region() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/videos"))
            .and(query_param("part", "status,contentDetails"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"items": [
                    status("ok", true, serde_json::Value::Null),
                    status("noembed", false, serde_json::Value::Null),
                    status("abroad", true, serde_json::json!({"allowed": ["US"]}))
                ]})),
            )
            .mount(&server)
            .await;
        let api = Api::with_base("test", "k".into(), &server.uri()).unwrap();
        let ids = ["ok", "noembed", "abroad", "gone"].map(String::from);
        let got = api.playable(&ids, "ES").await.unwrap();
        assert!(got["ok"]);
        assert!(!got["noembed"]);
        assert!(!got["abroad"]);
        assert!(!got["gone"]);
    }

    #[tokio::test]
    async fn recheck_unlinks_videos_blocked_in_the_region() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/videos"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"items": [
                    status("free", true, serde_json::Value::Null),
                    status("abroad", true, serde_json::json!({"allowed": ["US"]}))
                ]})),
            )
            .mount(&server)
            .await;
        let api = Api::with_base("test", "k".into(), &server.uri()).unwrap();
        let db = Db::open_in_memory().unwrap();
        db.test_insert_draft(7, "news", "output/nba/2026-12-23/x.md", "verified")
            .unwrap();
        let video = |id: &str| Video {
            id: id.into(),
            channel_id: "UCx".into(),
            channel_title: None,
            title: id.into(),
            published_at: "2026-12-23T04:00:00Z".into(),
        };
        db.upsert_videos("nba", &[video("free"), video("abroad")])
            .unwrap();
        db.link_story_video(7, "free", 2).unwrap();
        db.link_story_video(7, "abroad", 3).unwrap();
        let stories = [(7, "2026-12-23".parse().unwrap(), "news".to_string())];
        assert_eq!(recheck(&api, &db, &stories, "ES").await.unwrap(), 1);
        assert_eq!(db.story_video_ids(7).unwrap(), ["free"]);
    }

    #[test]
    fn linked_videos_join_the_story_media_once() {
        use crate::fetcher::extract::MediaItem;
        let db = Db::open_in_memory().unwrap();
        let story = 7;
        db.test_insert_draft(story, "news", "output/nba/2026-12-23/x.md", "verified")
            .unwrap();
        let embed = MediaItem {
            kind: MediaKind::YouTube,
            url: "https://www.youtube.com/embed/dup".into(),
            ..Default::default()
        };
        db.test_media(story, &serde_json::to_string(&[embed]).unwrap())
            .unwrap();
        let video = |id: &str| Video {
            id: id.into(),
            channel_id: "UCx".into(),
            channel_title: Some("NBA".into()),
            title: format!("clip {id}"),
            published_at: "2026-12-23T04:00:00Z".into(),
        };
        db.upsert_videos("nba", &[video("dup"), video("new")])
            .unwrap();
        db.link_story_video(story, "dup", 2).unwrap();
        db.link_story_video(story, "new", 3).unwrap();
        let media = db.story_media(story).unwrap();
        let urls: Vec<&str> = media.iter().map(|m| m.url.as_str()).collect();
        assert_eq!(
            urls,
            [
                "https://www.youtube.com/embed/dup",
                "https://www.youtube.com/watch?v=new"
            ]
        );
        assert_eq!(media[1].title.as_deref(), Some("clip new"));
        assert_eq!(media[1].author.as_deref(), Some("NBA"));
        assert_eq!(
            db.videos_between("nba", "2026-12-23T00:00:00Z", "2026-12-24T00:00:00Z")
                .unwrap()
                .len(),
            2
        );
    }
}
