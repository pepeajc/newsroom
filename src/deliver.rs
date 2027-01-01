//! Daily digest (ADR 028): the day's publishable drafts (`verified` or `approved_manual`) by email: one email
//! per configured `[[delivery.digests]]` (by export piece type, each with an optional `not_before` time), or one
//! with everything when none is configured.
//!
//! The digest is a second step after `run`/`publish`, on its own timer, so a human can approve or reject
//! drafts in between. Sending is idempotent per (area, day): `deliveries` remembers it, `--force` overrides.
//! Transports: `resend` (HTTPS API, key from the environment, never from `config/`) and `file` (digest only
//! written to disk). The rendered digest is always saved next to the drafts as `digest.html` / `digest.txt`.

use crate::config::{Area, Config, DeliverySettings, DigestSpec, Piece};
use crate::db::Db;
use crate::fetcher::extract::{MediaItem, MediaKind};
use crate::fetcher::schedule::{Game, GameTeam};
use crate::kb::{Kb, Kind, Tagger};
use crate::serve::{parse_front_matter, parse_media, parse_sources};
use crate::verifier_b::split_sentences;
use crate::writer;
use anyhow::{Context, Result, bail};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Duration;

/// One draft in the digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub story_id: i64,
    pub writer_id: String,
    pub title: String,
    pub section: String,
    pub event_date: Option<String>,
    pub body_md: String,
    pub sources: Vec<(String, String)>,
    pub image: Option<String>,
    /// Every media link of the draft (`image`, `youtube`, `tweet`), exactly as the source article carried them.
    pub media: Vec<(String, String)>,
    /// Export piece type (`cronica`, `noticia`, …) from the area's `[export]` rules; `None` without them.
    pub piece_type: Option<String>,
}

/// A rendered digest.
#[derive(Debug, Clone)]
pub struct Digest {
    pub subject: String,
    pub html: String,
    pub text: String,
    pub items: usize,
}

/// What `deliver` did.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Outcome {
    pub sent: bool,
    pub items: usize,
    pub recipients: usize,
    pub message: String,
}

/// Publishable drafts of `day` (the output day folder) in digest order.
pub fn collect(cfg: &Config, area: &Area, db: &Db, day: &str) -> Result<Vec<Item>> {
    let mut items = Vec::new();
    let unplayable = db.unplayable_videos()?;
    for row in db.drafts_of_area(area.id(), false)? {
        if !matches!(row.verification.as_str(), "verified" | "approved_manual") {
            continue;
        }
        if row.file_path.split('/').nth(2) != Some(day) {
            continue;
        }
        let path = cfg.root.join(&row.file_path);
        let content = std::fs::read_to_string(&path)
            .with_context(|| format!("cannot read {}", path.display()))?;
        let fm = parse_front_matter(&content);
        let (_, rest) = writer::split_front_matter(&content);
        let (title, body) = writer::split_draft(rest);
        let section = area
            .writer(&row.writer_id)
            .ok()
            .and_then(|w| w.section.clone())
            .unwrap_or_else(|| "News".to_string());
        let sources = fm
            .get("sources")
            .map(|s| parse_sources(s))
            .unwrap_or_default()
            .into_iter()
            .map(|s| (s.name, s.url))
            .collect();
        // The draft's own media (its main article) first, then what the story's other articles carried and the
        // videos matched to it (ADR 033): all of it from sources about the same event, never made up.
        let media: Vec<(String, String)> = fm
            .get("media")
            .map(|s| parse_media(s))
            .unwrap_or_default()
            .into_iter()
            .map(|m| (m.kind, m.url))
            .chain(
                db.story_media(row.story_id)?
                    .into_iter()
                    .map(|m| match m.kind {
                        MediaKind::Tweet => (
                            "tweet".to_string(),
                            crate::fetcher::extract::normalize_tweet_url(&m.url),
                        ),
                        k => (k.to_string(), m.url),
                    }),
            )
            // The draft's front matter still lists a video found unplayable for the readers (ADR 033).
            .filter(|(k, u)| {
                k != "youtube"
                    || !crate::fetcher::extract::youtube_video_id(u)
                        .is_some_and(|id| unplayable.contains(&id))
            })
            .fold(Vec::new(), |mut seen: Vec<(String, String)>, m| {
                // The same link twice (a quoted tweet, a repeated embed, a video as embed and watch URL) goes
                // out once.
                let video = |u: &str| crate::fetcher::extract::youtube_video_id(u);
                let dup = seen.iter().any(|(_, u)| {
                    *u == m.1 || (m.0 == "youtube" && video(u).is_some() && video(u) == video(&m.1))
                });
                if !dup {
                    seen.push(m);
                }
                seen
            });
        let image = media
            .iter()
            .find(|(k, _)| k == "image")
            .map(|(_, u)| u.clone());
        let piece_type = piece(area, db, row.story_id, &row.writer_id)?.map(|p| p.piece_type);
        items.push(Item {
            story_id: row.story_id,
            writer_id: row.writer_id.clone(),
            title: title
                .or_else(|| fm.get("title").cloned())
                .unwrap_or_default(),
            section,
            event_date: fm.get("event_date").cloned(),
            body_md: body,
            sources,
            image,
            media,
            piece_type,
        });
    }
    Ok(items)
}

/// The export piece of a draft: writer rule, else category rule (if its source kind is there), else default.
pub fn piece(area: &Area, db: &Db, story_id: i64, writer_id: &str) -> Result<Option<Piece>> {
    let names = db.story_sources(story_id)?;
    let kinds = area.source_kinds(names.iter().map(String::as_str));
    let label = db.story_label(story_id)?;
    let rumour = label.as_ref().is_some_and(|(_, r)| r != "none");
    Ok(area.piece_of(
        writer_id,
        label.as_ref().map(|(c, _)| c.as_str()),
        rumour,
        &kinds,
    ))
}

/// The digests `area` is emailed in: the configured ones, or a single `None` (everything) when there are none or
/// the area exports no piece types (its items would have no type to split by).
pub fn digests_of<'a>(settings: &'a DeliverySettings, area: &Area) -> Vec<Option<&'a DigestSpec>> {
    if settings.digests.is_empty() || area.settings.export.piece_types.is_empty() {
        vec![None]
    } else {
        settings.digests.iter().map(Some).collect()
    }
}

/// Whether an item belongs to a digest (`None` = the single digest with everything).
fn carries(spec: Option<&DigestSpec>, it: &Item) -> bool {
    spec.is_none_or(|s| {
        it.piece_type
            .as_ref()
            .is_some_and(|t| s.piece_types.contains(t))
    })
}

/// Machine-readable export of the day's publishable drafts, for another app to ingest (separate from the email).
/// Same selection as the digest (`verified` + `approved_manual`), whole day, no delivery state involved.
/// Feed schema v1 plus the additive v2 fields that are ready (`piece_type`, `subtype`, embed `id`/`kind`, media
/// `role`); `schema_version` moves to 2 once `teams` and `game` are exported too (ADR 028 amendment).
pub fn export_json(cfg: &Config, area: &Area, db: &Db, day: &str) -> Result<serde_json::Value> {
    export_json_of(cfg, area, db, day, None)
}

/// `export_json` limited to the pieces of one digest (its email attachment); `None` = the whole day.
pub fn export_json_of(
    cfg: &Config,
    area: &Area,
    db: &Db,
    day: &str,
    spec: Option<&DigestSpec>,
) -> Result<serde_json::Value> {
    let mut items = collect(cfg, area, db, day)?;
    items.retain(|it| carries(spec, it));
    items.sort_by_key(|it| (it.story_id, it.writer_id.clone())); // stable order for the consumer
    // The KB names teams the way the consumer expects (official name, abbreviation); without it, the feed's names.
    let tagger = Kb::load(&cfg.root, area.id())
        .ok()
        .and_then(|kb| Tagger::new(kb).ok());
    let mut typed = Vec::new();
    for it in items {
        let piece = piece(area, db, it.story_id, &it.writer_id)?;
        let game = match &piece {
            Some(p) => piece_game(area, db, it.story_id, p)?,
            None => None,
        };
        let found = db.story_media(it.story_id)?;
        typed.push((it, piece, game, found));
    }
    // An image is mandatory for the consumer app, except for the piece types the area lists as `image_optional`:
    // drafts without one are left out and listed, never given a made-up one.
    let optional = &area.settings.export.image_optional;
    let (items, no_image): (Vec<_>, Vec<_>) = typed.into_iter().partition(|(it, piece, _, _)| {
        it.image.is_some()
            || piece
                .as_ref()
                .is_some_and(|p| optional.contains(&p.piece_type))
    });
    let skipped_json = |it: &Item, reason: &str| serde_json::json!({ "story_id": it.story_id, "writer": it.writer_id, "title": it.title, "reason": reason });
    let skipped: Vec<serde_json::Value> = no_image
        .iter()
        .map(|(it, _, _, _)| skipped_json(it, "no image"))
        .collect();
    // Pieces of the types in `embeds_min` also need that many posts on X or YouTube videos, unless the editor scored
    // the story high enough for `embeds_optional_from` (ADR 028 amendments).
    let export = &area.settings.export;
    let mut few_embeds = Vec::new();
    let mut kept = Vec::new();
    for entry in items {
        let (it, piece, _, _) = &entry;
        let of_type = piece.as_ref().map(|p| p.piece_type.as_str()).unwrap_or("");
        let min = export.embeds_min.get(of_type).copied().unwrap_or(0);
        let enough = embed_count(&it.media) >= min
            || match export.embeds_optional_from.get(of_type) {
                Some(from) => db.story_score(it.story_id)?.is_some_and(|s| s >= *from),
                None => false,
            };
        if enough {
            kept.push(entry);
        } else {
            few_embeds.push(entry);
        }
    }
    let items = kept;
    let skipped_all: Vec<serde_json::Value> = skipped
        .iter()
        .cloned()
        .chain(
            few_embeds
                .iter()
                .map(|(it, _, _, _)| skipped_json(it, "no post on X or YouTube video")),
        )
        .collect();
    let items: Vec<serde_json::Value> = items
        .into_iter()
        .map(|(it, piece, game, found)| {
            let mut v = serde_json::json!({
                "id": format!("{}-{}-{}-{}", area.id(), day, it.story_id, it.writer_id),
                "story_id": it.story_id,
                "writer": it.writer_id,
                "section": it.section,
                "title": it.title,
                "body_markdown": it.body_md,
                "event_date": it.event_date,
                "slug": slugify(&it.title),
                "word_count": words(&it.body_md),
                "reading_time_min": reading_minutes(&it.body_md),
                "image": it.image,
                "embeds": embeds_json(&it.media, &found, &it.body_md, &area.settings.export.embed_titles),
                "media": media_json(&it.media, it.image.as_deref(), &found, &it.body_md),
                "has": {
                    "image": it.media.iter().any(|(k, _)| k == "image"),
                    "tweet": it.media.iter().any(|(k, _)| k == "tweet"),
                    "youtube": it.media.iter().any(|(k, _)| k == "youtube"),
                },
                "sources": it.sources.iter()
                    .map(|(name, url)| serde_json::json!({ "name": name, "url": url }))
                    .collect::<Vec<_>>(),
            });
            if let Some(p) = piece {
                let teams = match &game {
                    Some(g) => [(&g.home, "home"), (&g.away, "away")]
                        .into_iter()
                        .map(|(t, side)| {
                            let (name, abbr) = team_names(tagger.as_ref(), t);
                            serde_json::json!({ "name": name, "abbr": abbr, "side": side })
                        })
                        .collect(),
                    None => title_teams(
                        tagger.as_ref(),
                        &it.title,
                        it.event_date.as_deref().unwrap_or(day),
                    ),
                };
                if let (Some(tpl), Some(g)) = (area.settings.export.slugs.get(&p.piece_type), &game)
                {
                    let short = |t: &GameTeam| {
                        let name = team_names(tagger.as_ref(), t).0;
                        slugify(name.rsplit(' ').next().unwrap_or(&name))
                    };
                    if let Some(s) = game_slug(
                        tpl,
                        &area.settings.export.month_names,
                        g,
                        &short(&g.home),
                        &short(&g.away),
                    ) {
                        v["slug"] = s.into();
                    }
                }
                v["piece_type"] = p.piece_type.into();
                v["subtype"] = p.subtype.into();
                v["teams"] = teams.into();
                v["game"] = game.as_ref().map(game_json).unwrap_or_default();
                v["featured_player"] = game.as_ref().and_then(featured_player).into();
            }
            v
        })
        .collect();
    let count = |kind: &str| {
        items
            .iter()
            .filter(|i| i["has"][kind].as_bool() == Some(true))
            .count()
    };
    // Media is never invented: it is what the source article carried. The day-level check says what is missing.
    let coverage = serde_json::json!({
        "items_with_image": count("image"),
        "items_with_tweet": count("tweet"),
        "items_with_youtube": count("youtube"),
        "has_image": count("image") > 0,
        "has_tweet": count("tweet") > 0,
        "has_youtube": count("youtube") > 0,
        "has_tweet_and_youtube": count("tweet") > 0 && count("youtube") > 0,
        "items_with_tweet_and_youtube": items
            .iter()
            .filter(|i| i["has"]["tweet"].as_bool() == Some(true) && i["has"]["youtube"].as_bool() == Some(true))
            .count(),
    });
    Ok(serde_json::json!({
        "schema_version": if area.settings.export.piece_types.is_empty() { 1 } else { 2 },
        "coverage": coverage,
        "skipped_no_image": skipped,
        "skipped": skipped_all,
        "area": area.id(),
        "day": day,
        "language": area.settings.output_language,
        "generated_at": jiff::Timestamp::now().to_string(),
        "count": items.len(),
        "items": items,
    }))
}

/// Distinct posts on X and YouTube videos among a piece's media.
fn embed_count(media: &[(String, String)]) -> usize {
    media
        .iter()
        .filter(|(k, _)| k == "tweet" || k == "youtube")
        .map(|(_, u)| u)
        .collect::<std::collections::HashSet<_>>()
        .len()
}

/// The game a piece is about: the latest one stored with an article of the source kind its rule required
/// (a box score for a chronicle, a scoreboard entry for a pronóstico). Other pieces have none.
fn piece_game(area: &Area, db: &Db, story_id: i64, piece: &Piece) -> Result<Option<Game>> {
    let Some(kind) = piece.source else {
        return Ok(None);
    };
    let mut found = None;
    for (source, json) in db.story_games(story_id)? {
        if area.source_kinds([source.as_str()]).contains(&kind) {
            found = Some(serde_json::from_str(&json).context("stored game_json")?);
        }
    }
    Ok(found)
}

/// `(official name, abbreviation)` of a game team: from its KB card when the card knows the feed's name, else the
/// feed's own values.
fn team_names(tagger: Option<&Tagger>, t: &GameTeam) -> (String, Option<String>) {
    let card = tagger.and_then(|tg| {
        tg.kb.cards.iter().find(|c| {
            c.kind == Kind::Team
                && (c.name == t.name
                    || c.official_name.as_deref() == Some(t.name.as_str())
                    || c.aliases.contains(&t.name))
        })
    });
    match card {
        Some(c) => (
            c.official_name.clone().unwrap_or_else(|| c.name.clone()),
            c.abbr.clone().or_else(|| t.abbr.clone()),
        ),
        None => (t.name.clone(), t.abbr.clone()),
    }
}

/// Teams a piece without a game is about: the KB teams its title names, then the one team (`plays_for` on the event
/// date) of each player it names. Teams only mentioned in the body are left out. No KB, no teams.
fn title_teams(tagger: Option<&Tagger>, title: &str, date: &str) -> Vec<serde_json::Value> {
    let (Some(tg), Ok(date)) = (tagger, date.parse::<jiff::civil::Date>()) else {
        return vec![];
    };
    let kb = &tg.kb;
    let mut cards: Vec<usize> = Vec::new();
    let mentions = tg.index.scan(kb, title, date).mentions;
    for m in mentions
        .iter()
        .filter(|m| kb.cards[m.card].kind == Kind::Team)
    {
        cards.push(m.card);
    }
    for m in mentions
        .iter()
        .filter(|m| kb.cards[m.card].kind == Kind::Player)
    {
        let teams: Vec<usize> = kb
            .own_relations_on(m.card, date)
            .into_iter()
            .filter(|(r, _)| r.kind == "plays_for")
            .filter_map(|(r, _)| kb.index_of(&r.target))
            .collect();
        if let [only] = teams.as_slice() {
            cards.push(*only);
        }
    }
    let mut seen = std::collections::HashSet::new();
    cards
        .into_iter()
        .filter(|c| seen.insert(*c))
        .map(|c| {
            let card = &kb.cards[c];
            serde_json::json!({
                "name": card.official_name.as_deref().unwrap_or(&card.name),
                "abbr": card.abbr,
                "side": null,
            })
        })
        .collect()
}

fn game_json(g: &Game) -> serde_json::Value {
    let final_ = g.status == "final";
    serde_json::json!({
        "espn_game_id": g.espn_game_id,
        "date": g.date,
        "start_time_utc": g.start_time_utc,
        "arena": g.arena,
        "city": g.city,
        "status": g.status,
        "home_score": if final_ { g.home.score } else { None },
        "away_score": if final_ { g.away.score } else { None },
    })
}

/// Fills a slug template with the game's teams and day; `None` if the stored date is unreadable.
fn game_slug(tpl: &str, months: &[String], g: &Game, home: &str, away: &str) -> Option<String> {
    let d: jiff::civil::Date = g.date.parse().ok()?;
    let month = months
        .get(usize::try_from(d.month()).ok()? - 1)
        .map(String::as_str)
        .unwrap_or("");
    Some(
        tpl.replace("{home}", home)
            .replace("{away}", away)
            .replace("{day}", &d.day().to_string())
            .replace("{month}", &slugify(month))
            .replace("{year}", &d.year().to_string()),
    )
}

/// URL-safe last path segment: lowercase ASCII words joined by `-`, accents folded, at most 80 characters.
fn slugify(title: &str) -> String {
    let folded: String = title
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' | 'Á' | 'À' | 'Ä' | 'Â' => 'a',
            'é' | 'è' | 'ë' | 'ê' | 'É' | 'È' | 'Ë' | 'Ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' | 'Í' | 'Ì' | 'Ï' | 'Î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' | 'Ó' | 'Ò' | 'Ö' | 'Ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' | 'Ú' | 'Ù' | 'Ü' | 'Û' => 'u',
            'ñ' | 'Ñ' => 'n',
            'ç' | 'Ç' => 'c',
            c => c.to_ascii_lowercase(),
        })
        .collect();
    let mut slug = String::new();
    for word in folded
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
    {
        if slug.len() + word.len() + 1 > 80 {
            break;
        }
        if !slug.is_empty() {
            slug.push('-');
        }
        slug.push_str(word);
    }
    slug
}

fn words(md: &str) -> usize {
    md.split_whitespace().count()
}

/// Minutes of reading at 200 words/minute, clamped to 1–60 (the range the website accepts).
fn reading_minutes(md: &str) -> usize {
    words(md).div_ceil(200).clamp(1, 60)
}

/// Tweets and videos in the order they should appear: each `anchor` is a sentence copied literally from the body
/// that shares names or numbers with what the source page said around the post (or the video's title); the
/// embed goes after it. Unanchored embeds go last. The title comes from the area's templates, never a model.
fn embeds_json(
    media: &[(String, String)],
    found: &[MediaItem],
    body: &str,
    titles: &std::collections::BTreeMap<String, Vec<String>>,
) -> Vec<serde_json::Value> {
    let mut seen = std::collections::HashSet::new();
    let mut embeds: Vec<(Option<(usize, String)>, serde_json::Value)> = media
        .iter()
        .filter(|(_, url)| seen.insert(url.clone()))
        .filter_map(|(kind, url)| {
            let ty = match kind.as_str() {
                "tweet" => "twitter",
                "youtube" => "youtube",
                _ => return None,
            };
            let info = find_media(found, url);
            let (author, title, published) = if kind == "tweet" {
                (tweet_handle(url), None, tweet_time(url))
            } else {
                (
                    info.and_then(|m| m.author.clone()),
                    info.and_then(|m| m.title.clone()),
                    None,
                )
            };
            let clues: Vec<&str> = info
                .and_then(|m| m.context.as_deref())
                .into_iter()
                .chain(title.as_deref())
                .collect();
            let anchor = anchor(body, &clues);
            let heading = embed_title(
                titles.get(kind).map(Vec::as_slice).unwrap_or_default(),
                author.as_deref(),
                title.as_deref(),
            );
            Some((
                anchor.clone(),
                serde_json::json!({
                    "kind": kind, "embed_type": ty, "url": url,
                    "title": heading, "author": author,
                    // The post's or video's own text is not read (X disallows its oEmbed in robots.txt).
                    "text": null,
                    "published_at": published,
                    "anchor": anchor.map(|(_, s)| s),
                }),
            ))
        })
        .collect();
    embeds.sort_by_key(|(a, _)| a.as_ref().map_or(usize::MAX, |(pos, _)| *pos));
    embeds
        .into_iter()
        .enumerate()
        .map(|(i, (_, mut v))| {
            v["id"] = format!("e{}", i + 1).into();
            v
        })
        .collect()
}

/// Images only (tweets and videos go in `embeds`): the cover (`image`) has `role: "cover"`, any other `"body"`
/// (with an `anchor` when its caption names something a body sentence names). Size, caption and credit are what
/// the source page stated, else null.
fn media_json(
    media: &[(String, String)],
    cover: Option<&str>,
    found: &[MediaItem],
    body: &str,
) -> Vec<serde_json::Value> {
    let mut seen = std::collections::HashSet::new();
    media
        .iter()
        .filter(|(kind, url)| kind == "image" && seen.insert(url.clone()))
        .map(|(kind, url)| {
            let info = find_media(found, url);
            let is_cover = Some(url.as_str()) == cover;
            let caption = info.and_then(|m| m.caption.clone());
            let anchor = if is_cover {
                None
            } else {
                anchor(body, &caption.as_deref().into_iter().collect::<Vec<_>>()).map(|(_, s)| s)
            };
            serde_json::json!({
                "kind": kind, "url": url, "role": if is_cover { "cover" } else { "body" },
                "credit": info.and_then(|m| m.credit.clone()),
                "caption": caption,
                "width": info.and_then(|m| m.width),
                "height": info.and_then(|m| m.height),
                "anchor": anchor,
            })
        })
        .collect()
}

/// The stored details of a draft's media item (same URL; posts compared without query strings).
fn find_media<'a>(found: &'a [MediaItem], url: &str) -> Option<&'a MediaItem> {
    let bare = |u: &str| u.split(['?', '#']).next().unwrap_or(u).to_string();
    found.iter().find(|m| m.url == url).or_else(|| {
        found
            .iter()
            .find(|m| m.kind == MediaKind::Tweet && bare(&m.url) == bare(url))
    })
}

/// `@handle` of a post URL (`https://x.com/<handle>/status/<id>`).
fn tweet_handle(url: &str) -> Option<String> {
    let path = url.split("://").nth(1)?.split(['?', '#']).next()?;
    let mut parts = path.split('/');
    let (_host, handle, status) = (parts.next()?, parts.next()?, parts.next()?);
    (status == "status" && !handle.is_empty() && handle != "i").then(|| format!("@{handle}"))
}

/// When a post was published, read from its id (X ids carry their creation time since November 2010).
fn tweet_time(url: &str) -> Option<String> {
    let id: u64 = url
        .split("/status/")
        .nth(1)?
        .split(['?', '/', '#'])
        .next()?
        .parse()
        .ok()?;
    if id < 30_000_000_000 {
        return None; // older sequential ids carry no time
    }
    let ms = i64::try_from((id >> 22) + 1_288_834_974_657).ok()?;
    let ts = jiff::Timestamp::from_millisecond(ms).ok()?;
    Some(ts.strftime("%Y-%m-%dT%H:%M:%SZ").to_string())
}

/// First template whose placeholders are all known; the area's last template has none.
fn embed_title(templates: &[String], author: Option<&str>, title: Option<&str>) -> Option<String> {
    templates.iter().find_map(|tpl| {
        let names = crate::config::placeholders(tpl).ok()?;
        let mut out = tpl.clone();
        for name in names {
            let value = match name {
                "author" => author?,
                "title" => title?,
                _ => return None,
            };
            out = out.replace(&format!("{{{name}}}"), value);
        }
        Some(out)
    })
}

/// Names and numbers of a text: words of 3+ characters that start with a capital, and numbers of 2+ digits.
/// A sentence's first word counts too: names often open a sentence, and one stray word cannot reach two matches.
fn strong_tokens(text: &str) -> std::collections::HashSet<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .filter(|w| {
            let first = w.chars().next().unwrap_or(' ');
            (first.is_uppercase() && w.chars().count() >= 3)
                || (w.chars().all(|c| c.is_ascii_digit()) && w.len() >= 2)
        })
        .map(str::to_lowercase)
        .collect()
}

/// The body sentence (literal substring, with its byte position) sharing the most names and numbers with the
/// clues, at least two; ties go to the earlier sentence.
fn anchor(body: &str, clues: &[&str]) -> Option<(usize, String)> {
    let wanted: std::collections::HashSet<String> =
        clues.iter().flat_map(|c| strong_tokens(c)).collect();
    if wanted.len() < 2 {
        return None;
    }
    let mut best: Option<(usize, usize, String)> = None;
    for s in split_sentences(body) {
        let Some(pos) = body.find(&s) else {
            continue; // cleaned (table row, bullet): not a literal copy
        };
        let score = strong_tokens(&s).intersection(&wanted).count();
        if score >= 2 && best.as_ref().is_none_or(|(b, _, _)| score > *b) {
            best = Some((score, pos, s));
        }
    }
    best.map(|(_, pos, s)| (pos, s))
}

/// For a game not played yet, the better of the two teams' leaders by the same ESPN measure (season rating, or
/// points per game). Nothing when a team has none, the measures differ, or they tie.
fn featured_player(g: &Game) -> Option<String> {
    if g.status != "scheduled" {
        return None;
    }
    let (h, a) = (g.home.leader.as_ref()?, g.away.leader.as_ref()?);
    if h.category != a.category || h.value == a.value {
        return None;
    }
    Some(if h.value > a.value { &h.name } else { &a.name }.clone())
}

/// Groups items by section: `section_order` first, then the rest alphabetically; stable inside a section.
pub fn group_sections(items: Vec<Item>, order: &[String]) -> Vec<(String, Vec<Item>)> {
    let mut groups: Vec<(String, Vec<Item>)> = Vec::new();
    for it in items {
        match groups.iter_mut().find(|(s, _)| *s == it.section) {
            Some((_, list)) => list.push(it),
            None => groups.push((it.section.clone(), vec![it])),
        }
    }
    let rank = |name: &str| order.iter().position(|o| o == name).unwrap_or(order.len());
    groups.sort_by(|a, b| rank(&a.0).cmp(&rank(&b.0)).then_with(|| a.0.cmp(&b.0)));
    groups
}

/// Renders the digest (email-safe inline CSS, no scripts, remote images only if `images = true`).
pub fn render(
    settings: &DeliverySettings,
    area: &Area,
    day: &str,
    items: Vec<Item>,
    update: bool,
    spec: Option<&DigestSpec>,
) -> Digest {
    let count = items.len();
    let groups = group_sections(items, &settings.section_order);
    let heading = match spec {
        Some(s) => format!("{} · {} — {day}", area.settings.name, s.title),
        None => format!("{} — {day}", area.settings.name),
    };
    let mut subject = format!("{} · {heading}", settings.subject_prefix);
    if update {
        let _ = write!(subject, " ({})", settings.update_label);
    }

    let mut html = String::new();
    let _ = write!(
        html,
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>{}</title></head>\
         <body style=\"margin:0;background:#f6f7f9;font:16px/1.55 Georgia,serif;color:#1b1f24;\">\
         <div style=\"max-width:640px;margin:0 auto;padding:24px 16px;\">\
         <h1 style=\"font:700 24px/1.2 system-ui,sans-serif;margin:0 0 4px;\">{}</h1>",
        esc(&subject),
        esc(&heading)
    );
    if !settings.intro.is_empty() {
        let _ = write!(
            html,
            "<p style=\"color:#6a737d;margin:0 0 16px;font-family:system-ui,sans-serif;\">{}</p>",
            esc(&settings.intro)
        );
    }
    let mut text = format!("{heading}\n{}\n", "=".repeat(heading.chars().count()));
    if !settings.intro.is_empty() {
        let _ = writeln!(text, "{}\n", settings.intro);
    }
    for (section, list) in &groups {
        let _ = write!(
            html,
            "<h2 style=\"font:700 13px/1 system-ui,sans-serif;letter-spacing:.08em;text-transform:uppercase;\
             color:#0969da;border-bottom:2px solid #0969da;padding-bottom:6px;margin:28px 0 12px;\">{}</h2>",
            esc(section)
        );
        let _ = writeln!(text, "\n## {}\n", section.to_uppercase());
        for it in list {
            let _ = write!(
                html,
                "<div style=\"background:#fff;border:1px solid #e1e4e8;border-radius:8px;padding:16px;margin:0 0 14px;\">\
                 <h3 style=\"font:700 19px/1.3 system-ui,sans-serif;margin:0 0 8px;\">{}</h3>",
                esc(&it.title)
            );
            if settings.images
                && let Some(img) = it.image.as_deref().filter(|u| u.starts_with("https://"))
            {
                let _ = write!(
                    html,
                    "<img src=\"{}\" alt=\"\" width=\"600\" style=\"max-width:100%;height:auto;border-radius:6px;margin:0 0 10px;\">",
                    esc(img)
                );
            }
            html.push_str(&md_to_html(&it.body_md));
            let mut meta = Vec::new();
            if let Some(d) = &it.event_date {
                meta.push(esc(d));
            }
            for (name, url) in &it.sources {
                if url.starts_with("http://") || url.starts_with("https://") {
                    meta.push(format!(
                        "<a href=\"{}\" style=\"color:#6a737d;\">{}</a>",
                        esc(url),
                        esc(name)
                    ));
                }
            }
            if !meta.is_empty() {
                let _ = write!(
                    html,
                    "<p style=\"font:12px/1.4 system-ui,sans-serif;color:#6a737d;margin:10px 0 0;\">{}</p>",
                    meta.join(" · ")
                );
            }
            html.push_str("</div>");
            let _ = writeln!(text, "### {}\n\n{}\n", it.title, it.body_md.trim());
            if !it.sources.is_empty() {
                let names: Vec<&str> = it.sources.iter().map(|(n, _)| n.as_str()).collect();
                let _ = writeln!(text, "Sources: {}\n", names.join(", "));
            }
        }
    }
    if !settings.footer.is_empty() {
        let _ = write!(
            html,
            "<p style=\"font:12px/1.5 system-ui,sans-serif;color:#6a737d;margin:24px 0 0;\">{}</p>",
            esc(&settings.footer)
        );
        let _ = writeln!(text, "\n--\n{}", settings.footer);
    }
    html.push_str("</div></body></html>");
    Digest {
        subject,
        html,
        text,
        items: count,
    }
}

/// Options of one `deliver` call.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Render and save the digest, send nothing, record nothing.
    pub dry_run: bool,
    /// Send even if this (area, day) was already delivered, and before a digest's `not_before`.
    pub force: bool,
    /// Only this digest id (sent whatever its `not_before`); `None` = every digest that is due.
    pub digest: Option<String>,
}

/// What the next digest of (`area`, `day`) carries: every publishable draft, or (unless `force`) only those
/// no earlier digest of the day carried. Returns `(items to send, total publishable, is an update)`.
pub fn to_send(
    cfg: &Config,
    area: &Area,
    db: &Db,
    day: &str,
    force: bool,
) -> Result<(Vec<Item>, usize, bool)> {
    to_send_of(cfg, area, db, day, force, None)
}

/// `to_send` for one digest: only its piece types; an update if one of its pieces already went out today.
pub fn to_send_of(
    cfg: &Config,
    area: &Area,
    db: &Db,
    day: &str,
    force: bool,
    spec: Option<&DigestSpec>,
) -> Result<(Vec<Item>, usize, bool)> {
    let mut all = collect(cfg, area, db, day)?;
    all.retain(|it| carries(spec, it));
    let total = all.len();
    let delivered = db.delivered_items(area.id(), day)?;
    let update = !force
        && all
            .iter()
            .any(|i| delivered.contains(&(i.story_id, i.writer_id.clone())));
    let items = if force {
        all
    } else {
        all.into_iter()
            .filter(|i| !delivered.contains(&(i.story_id, i.writer_id.clone())))
            .collect()
    };
    Ok((items, total, update))
}

/// Builds, saves and (if enabled) sends the digests of `area` for `day`, one email each. Idempotent per draft:
/// a second call the same day sends only drafts approved since (an "update"); `force` sends everything again.
/// A digest whose `not_before` has not come yet (today, local time) waits, unless named or forced.
pub async fn deliver(
    cfg: &Config,
    db: &Db,
    area: &Area,
    day: &str,
    opts: Options,
) -> Result<Outcome> {
    let settings = &cfg.global.delivery;
    let all = digests_of(settings, area);
    let specs: Vec<Option<&DigestSpec>> = match &opts.digest {
        None => all,
        Some(id) => {
            let found: Vec<_> = all
                .into_iter()
                .filter(|s| s.is_some_and(|s| s.id == *id))
                .collect();
            if found.is_empty() {
                bail!("unknown digest '{id}' (see [[delivery.digests]] in config/global.toml)");
            }
            found
        }
    };
    let now = jiff::ZonedDateTime::now();
    let mut outs = Vec::new();
    for spec in specs {
        let label = spec.map_or_else(|| "digest".to_string(), |s| s.id.clone());
        let wait = waits(spec, &opts, day, &now.date().to_string(), now.time());
        if let Some(t) = wait {
            outs.push(Outcome {
                sent: false,
                items: 0,
                recipients: settings.to.len(),
                message: format!("{label}: waits until {:02}:{:02}", t.hour(), t.minute()),
            });
            continue;
        }
        let out = deliver_one(cfg, db, area, day, opts.dry_run, opts.force, spec).await?;
        let message = match spec {
            Some(_) => format!("{label}: {}", out.message),
            None => out.message.clone(),
        };
        outs.push(Outcome { message, ..out });
    }
    Ok(Outcome {
        sent: outs.iter().any(|o| o.sent),
        items: outs.iter().map(|o| o.items).sum(),
        recipients: settings.to.len(),
        message: outs
            .iter()
            .map(|o| o.message.as_str())
            .collect::<Vec<_>>()
            .join("; "),
    })
}

/// The `not_before` a scheduled send of `day` still waits for: only today's digests, never when one digest is
/// named (`--digest`) or the send is forced.
fn waits(
    spec: Option<&DigestSpec>,
    opts: &Options,
    day: &str,
    today: &str,
    now: jiff::civil::Time,
) -> Option<jiff::civil::Time> {
    spec.and_then(DigestSpec::not_before_time)
        .filter(|t| opts.digest.is_none() && !opts.force && day == today && now < *t)
}

/// One digest of the day (see `deliver`).
async fn deliver_one(
    cfg: &Config,
    db: &Db,
    area: &Area,
    day: &str,
    dry_run: bool,
    force: bool,
    spec: Option<&DigestSpec>,
) -> Result<Outcome> {
    let settings = &cfg.global.delivery;
    let (items, total, update) = to_send_of(cfg, area, db, day, force, spec)?;
    let recipients = settings.to.len();
    if items.is_empty() {
        let message = if total == 0 {
            format!("nothing to send: no ready drafts for {day}")
        } else {
            format!(
                "nothing new to send for {day}: {total} draft(s) already delivered (--force sends all again)"
            )
        };
        return Ok(Outcome {
            sent: false,
            items: 0,
            recipients,
            message,
        });
    }
    let keys: Vec<(i64, String)> = items
        .iter()
        .map(|i| (i.story_id, i.writer_id.clone()))
        .collect();
    let digest = render(settings, area, day, items, update, spec);
    let dir = digest_dir(cfg, area, day);
    std::fs::create_dir_all(&dir)?;
    // The first digest of the day keeps the plain names; updates are saved apart so nothing is overwritten.
    let base = spec.map_or_else(|| "digest".to_string(), |s| format!("digest-{}", s.id));
    let stem = if update {
        format!("{base}-update")
    } else {
        base
    };
    std::fs::write(dir.join(format!("{stem}.html")), &digest.html)?;
    std::fs::write(dir.join(format!("{stem}.txt")), &digest.text)?;
    // Each email carries the export of its own pieces (ADR 028 amendment); `export.json` keeps the whole day.
    let whole = serde_json::to_string_pretty(&export_json(cfg, area, db, day)?)?;
    std::fs::write(dir.join("export.json"), &whole)?;
    let attachment = match spec {
        None => (format!("newsroom-{}-{day}.json", area.id()), whole),
        Some(s) => (
            format!("newsroom-{}-{day}-{}.json", area.id(), s.id),
            serde_json::to_string_pretty(&export_json_of(cfg, area, db, day, spec)?)?,
        ),
    };
    let skipped = |message: String| Outcome {
        sent: false,
        items: digest.items,
        recipients,
        message,
    };
    if dry_run {
        return Ok(skipped(format!(
            "dry run: {} of {} item(s) saved in {}",
            digest.items,
            total,
            dir.display()
        )));
    }
    if !settings.enabled {
        return Ok(skipped(
            "delivery is disabled ([delivery].enabled = false); digest saved only".into(),
        ));
    }
    match settings.transport.as_str() {
        "file" => {}
        "resend" => send_resend(settings, &digest, &attachment).await?,
        other => bail!("unknown delivery transport '{other}'"),
    }
    db.mark_delivered(area.id(), day, &keys)?;
    db.record_delivery(
        area.id(),
        day,
        &settings.transport,
        recipients,
        db.delivered_items(area.id(), day)?.len(),
    )?;
    Ok(Outcome {
        sent: true,
        items: digest.items,
        recipients,
        message: format!(
            "{}digest of {} item(s) delivered via {} to {} recipient(s)",
            if update { "update " } else { "" },
            digest.items,
            settings.transport,
            recipients
        ),
    })
}

fn digest_dir(cfg: &Config, area: &Area, day: &str) -> PathBuf {
    cfg.root.join(writer::OUTPUT_DIR).join(area.id()).join(day)
}

/// Resend API: `POST {api_url}` with the key as bearer token.
async fn send_resend(
    settings: &DeliverySettings,
    digest: &Digest,
    attachment: &(String, String),
) -> Result<()> {
    let key = std::env::var(&settings.api_key_env)
        .ok()
        .filter(|k| !k.trim().is_empty())
        .with_context(|| {
            format!(
                "environment variable {} is not set (put it in env.local)",
                settings.api_key_env
            )
        })?;
    let payload = serde_json::json!({
        "from": settings.from,
        "to": settings.to,
        "subject": digest.subject,
        "html": digest.html,
        "text": digest.text,
        "attachments": [{ "filename": attachment.0, "content": base64(attachment.1.as_bytes()) }],
    });
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(30))
        .build()?;
    let resp = client
        .post(&settings.api_url)
        .bearer_auth(key.trim())
        .header("content-type", "application/json")
        .body(serde_json::to_vec(&payload)?)
        .send()
        .await
        .context("cannot reach the email API")?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        bail!(
            "email API answered {status}: {}",
            body.chars().take(300).collect::<String>()
        );
    }
    Ok(())
}

/// Standard base64 (RFC 4648, padded): the email API takes attachments encoded.
fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |acc, (i, b)| acc | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(T[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

// ------------------------------------------------------------------ Markdown → HTML

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Inline Markdown on already-trusted-for-nothing text: escapes first, then `**bold**`, `*em*`, `[t](https://…)`.
fn inline(s: &str) -> String {
    let mut out = esc(s);
    out = pairs(&out, "**", "<strong>", "</strong>");
    out = pairs(&out, "*", "<em>", "</em>");
    links(&out)
}

/// Replaces matched `delim … delim` pairs; an unmatched delimiter is left as is.
fn pairs(s: &str, delim: &str, open: &str, close: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find(delim) {
        let after = &rest[i + delim.len()..];
        match after.find(delim) {
            Some(j) if j > 0 => {
                out.push_str(&rest[..i]);
                out.push_str(open);
                out.push_str(&after[..j]);
                out.push_str(close);
                rest = &after[j + delim.len()..];
            }
            _ => {
                out.push_str(&rest[..i + delim.len()]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// `[text](https://url)` → anchor; other schemes are left as text.
fn links(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('[') {
        let tail = &rest[i..];
        let parsed = tail.find("](").and_then(|m| {
            let end = tail[m + 2..].find(')')? + m + 2;
            let url = &tail[m + 2..end];
            (url.starts_with("https://") || url.starts_with("http://"))
                .then(|| (&tail[1..m], url, end))
        });
        match parsed {
            Some((text, url, end)) => {
                out.push_str(&rest[..i]);
                let _ = write!(out, "<a href=\"{url}\" style=\"color:#0969da;\">{text}</a>");
                rest = &tail[end + 1..];
            }
            None => {
                out.push_str(&rest[..=i]);
                rest = &rest[i + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Small block-level Markdown: headings, paragraphs, lists and tables (what the writers produce).
pub fn md_to_html(md: &str) -> String {
    let md = md.replace("\r\n", "\n");
    let lines: Vec<&str> = md.lines().collect();
    let mut out = String::new();
    let mut i = 0;
    let p = "margin:0 0 10px;";
    while i < lines.len() {
        let line = lines[i].trim();
        if line.is_empty() {
            i += 1;
        } else if let Some(h) = line
            .strip_prefix("### ")
            .or_else(|| line.strip_prefix("## "))
            .or_else(|| line.strip_prefix("# "))
        {
            let _ = write!(
                out,
                "<h4 style=\"font:700 16px/1.3 system-ui,sans-serif;margin:14px 0 6px;\">{}</h4>",
                inline(h)
            );
            i += 1;
        } else if line.starts_with('|') {
            let mut rows = Vec::new();
            while i < lines.len() && lines[i].trim().starts_with('|') {
                rows.push(lines[i].trim());
                i += 1;
            }
            out.push_str(&table(&rows));
        } else if is_list_item(line) {
            let ordered = line.chars().next().is_some_and(|c| c.is_ascii_digit());
            let tag = if ordered { "ol" } else { "ul" };
            let _ = write!(out, "<{tag} style=\"margin:0 0 10px;padding-left:22px;\">");
            while i < lines.len() && is_list_item(lines[i].trim()) {
                let _ = write!(out, "<li>{}</li>", inline(strip_marker(lines[i].trim())));
                i += 1;
            }
            let _ = write!(out, "</{tag}>");
        } else {
            let mut para = Vec::new();
            while i < lines.len() {
                let l = lines[i].trim();
                if l.is_empty() || l.starts_with('#') || l.starts_with('|') || is_list_item(l) {
                    break;
                }
                para.push(l);
                i += 1;
            }
            let _ = write!(out, "<p style=\"{p}\">{}</p>", inline(&para.join(" ")));
        }
    }
    out
}

fn is_list_item(l: &str) -> bool {
    l.starts_with("- ")
        || l.starts_with("* ")
        || l.split_once(". ")
            .is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

fn strip_marker(l: &str) -> &str {
    if let Some(r) = l.strip_prefix("- ").or_else(|| l.strip_prefix("* ")) {
        r
    } else {
        l.split_once(". ").map_or(l, |(_, r)| r)
    }
}

fn table(rows: &[&str]) -> String {
    let cells = |r: &str| -> Vec<String> {
        r.trim_matches('|')
            .split('|')
            .map(|c| inline(c.trim()))
            .collect()
    };
    let is_sep = |r: &str| {
        r.trim_matches('|').split('|').all(|c| {
            !c.trim().is_empty() && c.trim().chars().all(|ch| matches!(ch, '-' | ':' | ' '))
        })
    };
    let mut out = String::from(
        "<table style=\"border-collapse:collapse;margin:0 0 10px;font:14px system-ui,sans-serif;\">",
    );
    let header = rows.len() > 1 && is_sep(rows[1]);
    for (n, r) in rows.iter().enumerate() {
        if header && n == 1 {
            continue;
        }
        let tag = if header && n == 0 { "th" } else { "td" };
        out.push_str("<tr>");
        for c in cells(r) {
            let _ = write!(
                out,
                "<{tag} style=\"border:1px solid #e1e4e8;padding:4px 8px;text-align:left;\">{c}</{tag}>"
            );
        }
        out.push_str("</tr>");
    }
    out.push_str("</table>");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::PieceRule;

    #[test]
    fn markdown_is_escaped_and_rendered() {
        let html = md_to_html(
            "Hola **mundo** y *tú* <script>x</script> [fuente](https://a.com/x) [mal](javascript:alert(1))\n\n\
             - uno\n- dos\n\n| A | B |\n|---|---|\n| 1 | 2 |\n",
        );
        assert!(html.contains("<strong>mundo</strong>") && html.contains("<em>tú</em>"));
        assert!(html.contains("&lt;script&gt;") && !html.contains("<script>"));
        assert!(html.contains("<a href=\"https://a.com/x\""));
        assert!(!html.contains("href=\"javascript"));
        assert!(html.contains("<li>uno</li>") && html.contains("<th "));
    }

    #[test]
    fn sections_follow_the_configured_order() {
        let item = |t: &str, s: &str| Item {
            story_id: 0,
            writer_id: String::new(),
            title: t.into(),
            section: s.into(),
            event_date: None,
            body_md: String::new(),
            sources: vec![],
            image: None,
            media: vec![],
            piece_type: None,
        };
        let g = group_sections(
            vec![
                item("a", "Noticias"),
                item("b", "Zeta"),
                item("c", "Resúmenes"),
                item("d", "Noticias"),
            ],
            &["Previas".into(), "Resúmenes".into(), "Noticias".into()],
        );
        let names: Vec<&str> = g.iter().map(|(s, _)| s.as_str()).collect();
        assert_eq!(names, ["Resúmenes", "Noticias", "Zeta"]);
        assert_eq!(g[1].1.len(), 2);
    }

    use wiremock::matchers::{body_partial_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// Real config with a temp root, two drafts of 2026-12-11 (one ready, one not) and an in-memory DB.
    fn setup(tmp: &std::path::Path) -> (Config, Db) {
        let mut cfg = Config::load(std::path::Path::new(env!("CARGO_MANIFEST_DIR"))).unwrap();
        cfg.root = tmp.to_path_buf();
        // The embed minimum has its own test; the rest look at other rules.
        for a in &mut cfg.areas {
            a.settings.export.embeds_min.clear();
        }
        let db = Db::open_in_memory().unwrap();
        let day = tmp.join("output/nba/2026-12-11");
        std::fs::create_dir_all(&day).unwrap();
        for (id, writer, status, title) in [
            (1, "recap", "verified", "Resumen listo"),
            (2, "market", "needs_review", "Dudoso"),
            (3, "market", "approved_manual", "Fichaje aprobado"),
            (4, "recap", "pending", "Aprobado tarde"),
        ] {
            let rel = format!("output/nba/2026-12-11/{id}-x--{writer}.md");
            let extra = if id == 1 {
                "  - kind: \"youtube\"\n    url: \"https://www.youtube.com/watch?v=abc\"\n  - kind: \"tweet\"\n    url: \"https://x.com/a/status/1\"\n  - kind: \"tweet\"\n    url: \"https://x.com/a/status/1\"\n"
            } else {
                ""
            };
            std::fs::write(
                tmp.join(&rel),
                format!("---\ntitle: {title}\nevent_date: 2026-12-10\nsources:\n  - name: Fuente\n    url: https://a.com/{id}\nmedia:\n  - kind: \"image\"\n    url: \"https://i.com/{id}.jpg\"\n{extra}---\n\n# {title}\n\nTexto **claro**.\n"),
            )
            .unwrap();
            db.test_insert_draft(id, writer, &rel, status).unwrap();
        }
        (cfg, db)
    }

    #[test]
    fn base64_matches_the_rfc_vectors() {
        for (plain, enc) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(plain.as_bytes()), enc);
        }
    }

    #[test]
    fn export_has_only_publishable_drafts_and_no_delivery_state() {
        let tmp = tempfile::tempdir().unwrap();
        let (cfg, db) = setup(tmp.path());
        let area = cfg.area("nba").unwrap();
        let v = export_json(&cfg, area, &db, "2026-12-11").unwrap();
        assert_eq!(v["schema_version"], 2);
        assert_eq!(v["count"], 2);
        let titles: Vec<_> = v["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["title"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(titles, ["Resumen listo", "Fichaje aprobado"]);
        assert_eq!(v["skipped_no_image"].as_array().unwrap().len(), 0);
        assert_eq!(v["items"][0]["sources"][0]["url"], "https://a.com/1");
        assert_eq!(v["items"][0]["image"], "https://i.com/1.jpg");
        assert_eq!(v["items"][0]["slug"], "resumen-listo");
        assert_eq!(v["items"][0]["reading_time_min"], 1);
        assert_eq!(v["items"][0]["embeds"][1]["embed_type"], "twitter");
        assert_eq!(
            slugify("¡Kawhi Leonard, baja 2 meses: cirugía!"),
            "kawhi-leonard-baja-2-meses-cirugia"
        );
        // Images only, the cover marked; the tweet repeated in the source goes out once, embeds numbered.
        assert_eq!(v["items"][0]["media"].as_array().unwrap().len(), 1);
        assert_eq!(v["items"][0]["media"][0]["role"], "cover");
        let embeds = v["items"][0]["embeds"].as_array().unwrap();
        assert_eq!(embeds.len(), 2);
        assert_eq!(embeds[1]["id"], "e2");
        assert_eq!(embeds[1]["kind"], "tweet");
        // No editor label in this setup: the area default.
        assert_eq!(v["items"][0]["piece_type"], "noticia");
        assert_eq!(v["items"][0]["subtype"], "general");
        assert_eq!(v["items"][0]["has"]["tweet"], true);
        assert_eq!(v["items"][1]["has"]["youtube"], false);
        assert_eq!(v["coverage"]["items_with_image"], 2);
        assert_eq!(v["coverage"]["items_with_youtube"], 1);
        assert_eq!(v["coverage"]["has_tweet_and_youtube"], true);
        assert!(
            v["items"][0]["body_markdown"]
                .as_str()
                .unwrap()
                .contains("**claro**")
        );
    }

    #[test]
    fn export_types_pieces_by_category_source_and_rumour() {
        let tmp = tempfile::tempdir().unwrap();
        let (cfg, db) = setup(tmp.path());
        db.test_label(1, "ESPN Box Scores", "games", "none")
            .unwrap();
        db.test_label(3, "ESPN NBA", "trades", "attributed")
            .unwrap();
        let v = export_json(&cfg, cfg.area("nba").unwrap(), &db, "2026-12-11").unwrap();
        assert_eq!(v["items"][0]["piece_type"], "cronica");
        assert_eq!(v["items"][0]["subtype"], "partido");
        assert_eq!(v["items"][1]["piece_type"], "noticia");
        assert_eq!(v["items"][1]["subtype"], "rumores");
    }

    /// A KB with three teams and one player, in the tmp root `setup` uses.
    fn write_kb(tmp: &std::path::Path) {
        let kb = tmp.join("kb");
        std::fs::create_dir_all(kb.join("nba/teams")).unwrap();
        std::fs::create_dir_all(kb.join("nba/players")).unwrap();
        std::fs::copy(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("kb/relations.toml"),
            kb.join("relations.toml"),
        )
        .unwrap();
        for (id, name, extra) in [
            (
                "los-angeles-clippers",
                "Los Angeles Clippers",
                "aliases = [\"Clippers\"]\nabbr = \"LAC\"\nofficial_name = \"LA Clippers\"\n",
            ),
            (
                "miami-heat",
                "Miami Heat",
                "aliases = [\"Heat\"]\nabbr = \"MIA\"\n",
            ),
            ("denver-nuggets", "Denver Nuggets", "abbr = \"DEN\"\n"),
        ] {
            std::fs::write(
                kb.join(format!("nba/teams/{id}.md")),
                format!("+++\nid = \"{id}\"\nkind = \"team\"\nname = \"{name}\"\n{extra}updated = 2026-12-08\n+++\n"),
            )
            .unwrap();
        }
        std::fs::write(
            kb.join("nba/players/aaron-gordon.md"),
            "+++\nid = \"aaron-gordon\"\nkind = \"player\"\nname = \"Aaron Gordon\"\nupdated = 2026-12-08\n\n[[relations]]\nkind = \"plays_for\"\ntarget = \"denver-nuggets\"\n+++\n",
        )
        .unwrap();
    }

    fn game(status: &str, date: &str, home: (&str, &str, u32), away: (&str, &str, u32)) -> String {
        let t =
            |(n, a, s): (&str, &str, u32)| serde_json::json!({ "name": n, "abbr": a, "score": s });
        serde_json::json!({
            "espn_game_id": "401", "date": date, "start_time_utc": format!("{date}T23:30:00Z"),
            "arena": "Crypto.com Arena", "city": "Los Angeles", "status": status,
            "home": t(home), "away": t(away),
        })
        .to_string()
    }

    #[test]
    fn export_v2_gives_game_pieces_their_game_and_teams_and_news_the_teams_of_its_title() {
        let tmp = tempfile::tempdir().unwrap();
        let (cfg, db) = setup(tmp.path());
        write_kb(tmp.path());
        db.test_label(1, "ESPN Box Scores", "games", "none")
            .unwrap();
        // ESPN's own names: "LA Clippers" is the card's official name, "MIA" its abbreviation as well.
        db.test_game(
            1,
            &game(
                "final",
                "2026-12-10",
                ("LA Clippers", "LAC", 110),
                ("Miami Heat", "MIA", 104),
            ),
        )
        .unwrap();
        db.test_label(3, "ESPN NBA", "trades", "none").unwrap();
        let rel = tmp.path().join("output/nba/2026-12-11/3-x--market.md");
        let text = std::fs::read_to_string(&rel).unwrap();
        std::fs::write(
            &rel,
            text.replace(
                "Fichaje aprobado",
                "Los Clippers preguntan por Aaron Gordon",
            ),
        )
        .unwrap();
        let v = export_json(&cfg, cfg.area("nba").unwrap(), &db, "2026-12-11").unwrap();
        assert_eq!(v["schema_version"], 2);
        let recap = &v["items"][0];
        assert_eq!(recap["piece_type"], "cronica");
        assert_eq!(
            recap["teams"],
            serde_json::json!([
                { "name": "LA Clippers", "abbr": "LAC", "side": "home" },
                { "name": "Miami Heat", "abbr": "MIA", "side": "away" },
            ])
        );
        assert_eq!(recap["game"]["status"], "final");
        assert_eq!(
            (
                recap["game"]["home_score"].clone(),
                recap["game"]["away_score"].clone()
            ),
            (110.into(), 104.into())
        );
        assert_eq!(recap["game"]["date"], "2026-12-10");
        assert_eq!(recap["slug"], "resumen-listo"); // only pronósticos have a slug template
        let news = &v["items"][1];
        assert_eq!(news["piece_type"], "noticia");
        assert_eq!(news["game"], serde_json::Value::Null);
        // The team named, then the team of the player named; no side.
        assert_eq!(
            news["teams"],
            serde_json::json!([
                { "name": "LA Clippers", "abbr": "LAC", "side": null },
                { "name": "Denver Nuggets", "abbr": "DEN", "side": null },
            ])
        );
    }

    #[test]
    fn a_pronostico_is_slugged_by_its_teams_and_game_day_with_no_score() {
        let tmp = tempfile::tempdir().unwrap();
        let (cfg, db) = setup(tmp.path());
        db.test_label(1, "ESPN Scoreboard", "previews", "none")
            .unwrap();
        db.test_game(
            1,
            &game(
                "scheduled",
                "2026-03-09",
                ("Milwaukee Bucks", "MIL", 0),
                ("Orlando Magic", "ORL", 0),
            ),
        )
        .unwrap();
        // No KB in this root: the feed's names and abbreviations are kept.
        let v = export_json(&cfg, cfg.area("nba").unwrap(), &db, "2026-12-11").unwrap();
        let p = &v["items"][0];
        assert_eq!(p["piece_type"], "pronostico");
        assert_eq!(p["slug"], "nba-pronostico-bucks-vs-magic-9-marzo-2026");
        assert_eq!(
            p["teams"][0],
            serde_json::json!({ "name": "Milwaukee Bucks", "abbr": "MIL", "side": "home" })
        );
        assert_eq!(p["game"]["home_score"], serde_json::Value::Null);
        assert_eq!(p["featured_player"], serde_json::Value::Null);
        // A news piece without a KB has no teams, but the key is there.
        assert_eq!(v["items"][1]["teams"], serde_json::json!([]));
    }

    #[test]
    fn embeds_get_a_title_author_time_and_a_literal_anchor_and_are_ordered_by_it() {
        let tmp = tempfile::tempdir().unwrap();
        let (cfg, db) = setup(tmp.path());
        let rel = "output/nba/2026-12-11/1-x--recap.md";
        let text = std::fs::read_to_string(tmp.path().join(rel)).unwrap();
        let tweet = "https://x.com/Boardroom/status/1870000000000000000";
        let text = text
            .replace("https://x.com/a/status/1", tweet)
            .replace(
                "Texto **claro**.",
                "Los Lakers ganaron en casa.\n\nLeBron James firmó 30 puntos ante Denver.\n\nAnthony Davis volvió a jugar.",
            );
        std::fs::write(tmp.path().join(rel), text).unwrap();
        // What the source pages said: the paragraph around the post, the video's own title and channel, the image size.
        db.test_media(1, &serde_json::json!([
            { "kind": "image", "url": "https://i.com/1.jpg", "caption": null, "width": 1296, "height": 729 },
            { "kind": "tweet", "url": format!("{tweet}?s=20"),
              "context": "LeBron James scored 30 points against Denver, as Boardroom noted:" },
            { "kind": "youtube", "url": "https://www.youtube.com/watch?v=abc",
              "title": "Anthony Davis returns vs Nuggets", "author": "NBA" },
        ]).to_string())
        .unwrap();
        let v = export_json(&cfg, cfg.area("nba").unwrap(), &db, "2026-12-11").unwrap();
        let it = &v["items"][0];
        let e = it["embeds"].as_array().unwrap();
        assert_eq!(e.len(), 2, "{e:?}");
        // The post anchors to the LeBron sentence (James, 30, Denver), so it comes first.
        assert_eq!(e[0]["id"], "e1");
        assert_eq!(e[0]["url"], tweet);
        assert_eq!(e[0]["author"], "@Boardroom");
        assert_eq!(e[0]["title"], "Publicación de @Boardroom en X");
        assert_eq!(e[0]["anchor"], "LeBron James firmó 30 puntos ante Denver.");
        assert_eq!(e[0]["published_at"], "2024-12-20T06:55:17Z");
        assert_eq!(e[0]["text"], serde_json::Value::Null);
        assert!(
            it["body_markdown"]
                .as_str()
                .unwrap()
                .contains(e[0]["anchor"].as_str().unwrap())
        );
        // The video title shares two names ("Anthony", "Davis") with one sentence: enough to anchor it.
        assert_eq!(e[1]["title"], "Vídeo: Anthony Davis returns vs Nuggets");
        assert_eq!(e[1]["author"], "NBA");
        assert_eq!(e[1]["anchor"], "Anthony Davis volvió a jugar.");
        let m = &it["media"][0];
        assert_eq!(
            (m["width"].as_u64(), m["height"].as_u64()),
            (Some(1296), Some(729))
        );
        assert_eq!(m["credit"], serde_json::Value::Null);
        assert_eq!(m["anchor"], serde_json::Value::Null); // cover
    }

    #[test]
    fn an_embed_without_details_keeps_a_plain_title_and_no_anchor() {
        let titles: std::collections::BTreeMap<String, Vec<String>> = [(
            "youtube".to_string(),
            vec![
                "Vídeo: {title}".to_string(),
                "Vídeo de {author}".to_string(),
                "Vídeo".to_string(),
            ],
        )]
        .into();
        let e = embeds_json(
            &[("youtube".into(), "https://www.youtube.com/watch?v=z".into())],
            &[],
            "Un texto con Nombres Propios y 25 puntos.",
            &titles,
        );
        assert_eq!(e[0]["title"], "Vídeo");
        assert_eq!(e[0]["anchor"], serde_json::Value::Null);
        assert_eq!(
            embed_title(&titles["youtube"], Some("NBA"), None).unwrap(),
            "Vídeo de NBA"
        );
        // One shared name is not enough to place an embed.
        assert!(anchor("Luka Doncic anotó.", &["Luka scored"]).is_none());
        assert_eq!(tweet_handle("https://x.com/i/status/1"), None);
        assert_eq!(tweet_time("https://x.com/a/status/12345"), None);
    }

    #[test]
    fn the_featured_player_is_the_better_rated_leader_of_a_game_not_played_yet() {
        use crate::fetcher::schedule::Leader;
        let team = |n: &str, l: Option<(&str, f64, &str)>| GameTeam {
            name: n.into(),
            abbr: None,
            score: None,
            leader: l.map(|(name, value, cat)| Leader {
                name: name.into(),
                value,
                category: cat.into(),
            }),
        };
        let mut g: Game = serde_json::from_str(&game(
            "scheduled",
            "2026-12-23",
            ("Los Angeles Lakers", "LAL", 0),
            ("Cleveland Cavaliers", "CLE", 0),
        ))
        .unwrap();
        // Stored before leaders were read: no player.
        assert_eq!(featured_player(&g), None);
        g.home = team(
            "Los Angeles Lakers",
            Some(("Anthony Davis", 44.69, "rating")),
        );
        g.away = team(
            "Cleveland Cavaliers",
            Some(("Donovan Mitchell", 39.73, "rating")),
        );
        assert_eq!(featured_player(&g).as_deref(), Some("Anthony Davis"));
        g.away = team(
            "Cleveland Cavaliers",
            Some(("Donovan Mitchell", 29.0, "pointsPerGame")),
        );
        assert_eq!(featured_player(&g), None); // different measures are not compared
        g.status = "final".into();
        assert_eq!(featured_player(&g), None);
    }

    #[test]
    fn export_keeps_an_imageless_piece_only_if_its_type_allows_it() {
        let tmp = tempfile::tempdir().unwrap();
        let (cfg, db) = setup(tmp.path());
        for id in [1, 3] {
            let rel = if id == 1 {
                "output/nba/2026-12-11/1-x--recap.md"
            } else {
                "output/nba/2026-12-11/3-x--market.md"
            };
            let text = std::fs::read_to_string(tmp.path().join(rel)).unwrap();
            std::fs::write(
                tmp.path().join(rel),
                text.replace("kind: \"image\"", "kind: \"video\""),
            )
            .unwrap();
        }
        db.test_label(1, "ESPN Scoreboard", "previews", "none")
            .unwrap();
        let v = export_json(&cfg, cfg.area("nba").unwrap(), &db, "2026-12-11").unwrap();
        assert_eq!(v["count"], 1);
        assert_eq!(v["items"][0]["piece_type"], "pronostico");
        assert_eq!(v["items"][0]["image"], serde_json::Value::Null);
        assert_eq!(v["skipped_no_image"][0]["story_id"], 3);
    }

    #[test]
    fn export_needs_an_embed_where_the_type_asks_for_one_and_takes_the_story_videos() {
        let tmp = tempfile::tempdir().unwrap();
        let (mut cfg, db) = setup(tmp.path());
        let area = cfg.areas.iter_mut().find(|a| a.id() == "nba").unwrap();
        area.settings.export.embeds_min.insert("noticia".into(), 1);
        area.settings.export.embeds_min.insert("cronica".into(), 1);
        // Story 3 (market news) has no embed of its own: skipped until a matched video joins the story.
        db.test_label(3, "ESPN", "trade", "none").unwrap();
        let v = export_json(&cfg, cfg.area("nba").unwrap(), &db, "2026-12-11").unwrap();
        let skipped = v["skipped"].as_array().unwrap();
        assert!(
            skipped
                .iter()
                .any(|s| s["story_id"] == 3 && s["reason"] == "no post on X or YouTube video"),
            "{skipped:?}"
        );
        // Story 1 carries a tweet and a video in its draft: kept.
        assert!(
            v["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|i| i["story_id"] == 1)
        );
        // Main news (test_label scores 8) goes out without an embed from the configured score on, not below it.
        for (from, kept) in [(8, true), (9, false)] {
            let area = cfg.areas.iter_mut().find(|a| a.id() == "nba").unwrap();
            area.settings
                .export
                .embeds_optional_from
                .insert("noticia".into(), from);
            let v = export_json(&cfg, cfg.area("nba").unwrap(), &db, "2026-12-11").unwrap();
            let it = v["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|i| i["story_id"] == 3);
            assert_eq!(it.is_some(), kept, "from {from}");
            if let Some(it) = it {
                assert_eq!(it["embeds"], serde_json::json!([]));
            }
        }
        db.upsert_videos(
            "nba",
            &[crate::db::Video {
                id: "vid12345678".into(),
                channel_id: "UCWJ2lWNubArHWmf3FIHbfcQ".into(),
                channel_title: Some("NBA".into()),
                title: "Trade talk".into(),
                published_at: "2026-12-11T10:00:00Z".into(),
            }],
        )
        .unwrap();
        db.link_story_video(3, "vid12345678", 3).unwrap();
        let v = export_json(&cfg, cfg.area("nba").unwrap(), &db, "2026-12-11").unwrap();
        let it = v["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["story_id"] == 3)
            .expect("story 3 now has a video");
        assert_eq!(it["has"]["youtube"], true);
        assert_eq!(v["coverage"]["items_with_tweet_and_youtube"], 1);
        // Every video found blocked in the readers' country, the one in story 1's front matter included.
        let ids: Vec<String> = v["items"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|i| i["embeds"].as_array().unwrap())
            .filter_map(|e| crate::fetcher::extract::youtube_video_id(e["url"].as_str()?))
            .collect();
        assert!(ids.len() >= 2, "{ids:?}");
        for id in &ids {
            db.record_video_check(id, false).unwrap();
        }
        let v = export_json(&cfg, cfg.area("nba").unwrap(), &db, "2026-12-11").unwrap();
        assert_eq!(v["coverage"]["items_with_youtube"], 0);
        assert!(
            v["skipped"]
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["story_id"] == 3)
        );
    }

    #[test]
    fn export_skips_drafts_without_an_image() {
        let tmp = tempfile::tempdir().unwrap();
        let (cfg, db) = setup(tmp.path());
        let rel = "output/nba/2026-12-11/1-x--recap.md";
        let text = std::fs::read_to_string(tmp.path().join(rel)).unwrap();
        let text = text.replace("kind: \"image\"", "kind: \"video\"");
        std::fs::write(tmp.path().join(rel), text).unwrap();
        let v = export_json(&cfg, cfg.area("nba").unwrap(), &db, "2026-12-11").unwrap();
        assert_eq!(v["count"], 1);
        assert_eq!(v["skipped_no_image"][0]["title"], "Resumen listo");
    }

    #[tokio::test]
    async fn digest_is_sent_once_per_day_and_only_with_publishable_drafts() {
        let tmp = tempfile::tempdir().unwrap();
        let (mut cfg, db) = setup(tmp.path());
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/emails"))
            .and(header("authorization", "Bearer k-test"))
            .and(body_partial_json(serde_json::json!({
                "to": ["a@b.es"],
                "attachments": [{ "filename": "newsroom-nba-2026-12-11.json" }]
            })))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({ "id": "1" })),
            )
            .expect(3)
            .mount(&server)
            .await;
        let key = "NEWSROOM_TEST_RESEND_KEY";
        // SAFETY: unique variable name, only this test touches it.
        unsafe { std::env::set_var(key, "k-test") };
        let d = &mut cfg.global.delivery;
        d.enabled = true;
        d.from = "N <n@b.es>".into();
        d.to = vec!["a@b.es".into()];
        d.api_url = format!("{}/emails", server.uri());
        d.api_key_env = key.into();
        d.digests.clear(); // the single digest of the day (no [[delivery.digests]])
        let area = cfg.area("nba").unwrap();
        let day = "2026-12-11";

        let dry = deliver(
            &cfg,
            &db,
            area,
            day,
            Options {
                dry_run: true,
                ..Options::default()
            },
        )
        .await
        .unwrap();
        assert!(!dry.sent && dry.items == 2);
        assert!(db.delivery("nba", day).unwrap().is_none());
        let html =
            std::fs::read_to_string(tmp.path().join("output/nba/2026-12-11/digest.html")).unwrap();
        assert!(
            html.contains("Resumen listo")
                && html.contains("Fichaje aprobado")
                && !html.contains("Dudoso")
        );
        assert!(html.find("Resúmenes").unwrap() < html.find("Noticias").unwrap());

        let first = deliver(&cfg, &db, area, day, Options::default())
            .await
            .unwrap();
        assert!(first.sent && first.recipients == 1);
        let again = deliver(&cfg, &db, area, day, Options::default())
            .await
            .unwrap();
        assert!(!again.sent && again.message.contains("nothing new"));

        // A draft approved after the first digest goes out alone, as an update saved apart.
        db.set_verification(4, "recap", "approved_manual").unwrap();
        let (pending, total, update) = to_send(&cfg, area, &db, day, false).unwrap();
        assert_eq!((pending.len(), total, update), (1, 3, true));
        let late = deliver(&cfg, &db, area, day, Options::default())
            .await
            .unwrap();
        assert!(late.sent && late.items == 1 && late.message.starts_with("update"));
        let upd =
            std::fs::read_to_string(tmp.path().join("output/nba/2026-12-11/digest-update.html"))
                .unwrap();
        assert!(upd.contains("Aprobado tarde") && !upd.contains("Resumen listo"));
        assert!(upd.contains(&format!("({})", cfg.global.delivery.update_label)));

        let forced = deliver(
            &cfg,
            &db,
            area,
            day,
            Options {
                force: true,
                ..Options::default()
            },
        )
        .await
        .unwrap();
        assert!(forced.sent && forced.items == 3);

        let none = deliver(&cfg, &db, area, "2026-01-01", Options::default())
            .await
            .unwrap();
        assert!(!none.sent && none.items == 0);
    }

    #[tokio::test]
    async fn each_digest_carries_its_piece_types_and_its_own_export() {
        let tmp = tempfile::tempdir().unwrap();
        let (mut cfg, db) = setup(tmp.path());
        // Recaps count as chronicles here (the real rule needs a results source and a games label).
        let nba = cfg.areas.iter_mut().find(|a| a.id() == "nba").unwrap();
        let rule = nba.settings.export.categories["games"].clone();
        nba.settings.export.writers.insert(
            "recap".into(),
            PieceRule {
                requires_source: None,
                ..rule
            },
        );
        let server = MockServer::start().await;
        for (file, subject) in [
            ("newsroom-nba-2026-12-11-cronicas.json", "Crónicas"),
            ("newsroom-nba-2026-12-11-noticias.json", "Noticias"),
        ] {
            Mock::given(method("POST"))
                .and(path("/emails"))
                .and(body_partial_json(
                    serde_json::json!({ "attachments": [{ "filename": file }] }),
                ))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(serde_json::json!({ "id": subject })),
                )
                .expect(1)
                .mount(&server)
                .await;
        }
        let key = "NEWSROOM_TEST_RESEND_KEY_DIGESTS";
        // SAFETY: unique variable name, only this test touches it.
        unsafe { std::env::set_var(key, "k") };
        let d = &mut cfg.global.delivery;
        d.enabled = true;
        d.from = "N <n@b.es>".into();
        d.to = vec!["a@b.es".into()];
        d.api_url = format!("{}/emails", server.uri());
        d.api_key_env = key.into();
        assert_eq!(
            d.digests.len(),
            3,
            "config/global.toml defines three digests"
        );
        let area = cfg.area("nba").unwrap();
        let day = "2026-12-11";

        let out = deliver(&cfg, &db, area, day, Options::default())
            .await
            .unwrap();
        assert!(out.sent && out.items == 2, "{}", out.message);
        assert!(out.message.contains("previas: nothing to send"));
        let dir = tmp.path().join("output/nba/2026-12-11");
        let cron = std::fs::read_to_string(dir.join("digest-cronicas.html")).unwrap();
        let news = std::fs::read_to_string(dir.join("digest-noticias.html")).unwrap();
        assert!(cron.contains("Resumen listo") && !cron.contains("Fichaje aprobado"));
        assert!(news.contains("Fichaje aprobado") && !news.contains("Resumen listo"));
        assert!(cron.contains("Crónicas"));
        // export.json keeps the whole day; each attachment only its pieces.
        let whole: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("export.json")).unwrap())
                .unwrap();
        assert_eq!(whole["count"], 2);
        let spec = cfg
            .global
            .delivery
            .digests
            .iter()
            .find(|s| s.id == "noticias");
        let part = export_json_of(&cfg, area, &db, day, spec).unwrap();
        assert_eq!(part["count"], 1);
        assert_eq!(part["items"][0]["title"], "Fichaje aprobado");

        // A late chronicle is an update of the chronicles only; --digest picks one digest; unknown ids fail.
        db.set_verification(4, "recap", "approved_manual").unwrap();
        let spec = cfg
            .global
            .delivery
            .digests
            .iter()
            .find(|s| s.id == "noticias");
        let (items, _, update) = to_send_of(&cfg, area, &db, day, false, spec).unwrap();
        assert!(items.is_empty() && update);
        let only = Options {
            dry_run: true,
            digest: Some("cronicas".into()),
            ..Options::default()
        };
        let late = deliver(&cfg, &db, area, day, only).await.unwrap();
        assert!(
            late.items == 1 && late.message.starts_with("cronicas: dry run"),
            "{}",
            late.message
        );
        assert!(dir.join("digest-cronicas-update.html").exists());
        let bad = Options {
            digest: Some("nope".into()),
            ..Options::default()
        };
        assert!(deliver(&cfg, &db, area, day, bad).await.is_err());
    }

    #[test]
    fn a_digest_waits_for_its_time_only_when_scheduled_today() {
        let spec = DigestSpec {
            id: "previas".into(),
            title: "Previas".into(),
            piece_types: vec!["pronostico".into()],
            not_before: Some("16:30".into()),
        };
        let t = |s: &str| s.parse::<jiff::civil::Time>().unwrap();
        let o = Options::default();
        let today = "2026-12-23";
        assert_eq!(
            waits(Some(&spec), &o, today, today, t("09:00")),
            Some(t("16:30"))
        );
        assert_eq!(waits(Some(&spec), &o, today, today, t("17:00")), None);
        assert_eq!(
            waits(Some(&spec), &o, "2026-12-22", today, t("09:00")),
            None
        );
        let forced = Options {
            force: true,
            ..Options::default()
        };
        assert_eq!(waits(Some(&spec), &forced, today, today, t("09:00")), None);
        let named = Options {
            digest: Some("previas".into()),
            ..Options::default()
        };
        assert_eq!(waits(Some(&spec), &named, today, today, t("09:00")), None);
        assert_eq!(waits(None, &o, today, today, t("09:00")), None);
    }

    #[tokio::test]
    async fn api_error_is_reported_and_not_recorded() {
        let tmp = tempfile::tempdir().unwrap();
        let (mut cfg, db) = setup(tmp.path());
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(403).set_body_string("domain not verified"))
            .mount(&server)
            .await;
        let key = "NEWSROOM_TEST_RESEND_KEY_ERR";
        // SAFETY: unique variable name, only this test touches it.
        unsafe { std::env::set_var(key, "k") };
        let d = &mut cfg.global.delivery;
        d.enabled = true;
        d.to = vec!["a@b.es".into()];
        d.api_url = format!("{}/emails", server.uri());
        d.api_key_env = key.into();
        let area = cfg.area("nba").unwrap();
        let err = deliver(&cfg, &db, area, "2026-12-11", Options::default())
            .await
            .unwrap_err();
        assert!(
            format!("{err:#}").contains("403")
                && format!("{err:#}").contains("domain not verified")
        );
        assert!(db.delivery("nba", "2026-12-11").unwrap().is_none());
    }
}
