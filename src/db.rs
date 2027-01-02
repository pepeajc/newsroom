//! SQLite persistence (`data/news.db`, docs/PLAN.md §8, ADR 007).
//! Migrations are numbered and tracked with `PRAGMA user_version`; never edit a shipped one,
//! append a new one instead.

use crate::dedup;
use crate::fetcher::Item;
use crate::kb::Tagger;
use anyhow::{Context, Result};
use jiff::{SignedDuration, Timestamp};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;

/// Timestamps are stored as `YYYY-MM-DDTHH:MM:SSZ` (UTC) so they sort and compare as text.
const TS_FORMAT: &str = "%Y-%m-%dT%H:%M:%SZ";
const NOW_SQL: &str = "(strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))";

/// Window around an article's date in which another article may be the same story.
pub const STORY_WINDOW: SignedDuration = SignedDuration::from_hours(48);
/// Window of the entity tier (ADR 013): previews come ~1.5 days before the recap of the game.
pub const ENTITY_WINDOW: SignedDuration = SignedDuration::from_hours(24);

fn migrations() -> Vec<String> {
    vec![
        format!(
            "
        CREATE TABLE stories (
          id INTEGER PRIMARY KEY,
          area TEXT NOT NULL,
          ref_title TEXT NOT NULL,
          created_at TEXT NOT NULL DEFAULT {NOW_SQL}
        );
        CREATE TABLE articles (
          id INTEGER PRIMARY KEY,
          area TEXT NOT NULL,
          url TEXT NOT NULL,
          normalized_url TEXT UNIQUE NOT NULL,
          source TEXT NOT NULL,
          language TEXT NOT NULL,
          title TEXT NOT NULL,
          summary TEXT,
          body TEXT,
          published_at TEXT,
          story_id INTEGER REFERENCES stories(id),
          state TEXT NOT NULL DEFAULT 'new',
          error TEXT,
          created_at TEXT NOT NULL DEFAULT {NOW_SQL}
        );
        CREATE INDEX idx_articles_area_state ON articles(area, state);
        CREATE INDEX idx_articles_story ON articles(story_id);
        CREATE TABLE evaluations (
          article_id INTEGER PRIMARY KEY REFERENCES articles(id),
          model TEXT NOT NULL, score INTEGER, category TEXT,
          writers TEXT,
          reason TEXT, prompt_version TEXT,
          created_at TEXT NOT NULL DEFAULT {NOW_SQL}
        );
        CREATE TABLE fact_sheets (
          story_id INTEGER PRIMARY KEY REFERENCES stories(id),
          model TEXT NOT NULL, json TEXT NOT NULL,
          entities TEXT,
          dropped_facts INTEGER DEFAULT 0,
          created_at TEXT NOT NULL DEFAULT {NOW_SQL}
        );
        CREATE TABLE drafts (
          id INTEGER PRIMARY KEY,
          story_id INTEGER NOT NULL REFERENCES stories(id),
          writer_id TEXT NOT NULL, model TEXT NOT NULL,
          file_path TEXT NOT NULL,
          verification TEXT NOT NULL,
          attempts INTEGER DEFAULT 1,
          report TEXT,
          duration_s REAL,
          created_at TEXT NOT NULL DEFAULT {NOW_SQL},
          UNIQUE(story_id, writer_id)
        );
        "
        ),
        // Phase 4 (ADR 008): why the prefilter or the editor skipped an article, the editor's
        // rumour label, and when an evaluation won a daily slot.
        "
        ALTER TABLE articles ADD COLUMN skip_reason TEXT;
        ALTER TABLE evaluations ADD COLUMN rumour TEXT;
        ALTER TABLE evaluations ADD COLUMN approved_at TEXT;
        "
        .to_string(),
        // Phase B: multimedia extracted from article pages (images, YouTube, tweets).
        // Stored as JSON: [{ kind, url, caption? }].
        "
        ALTER TABLE articles ADD COLUMN media TEXT DEFAULT '[]';
        "
        .to_string(),
        // ADR 028: one row per (area, day) digest delivered, so a re-run never mails twice.
        format!(
            "
        CREATE TABLE deliveries (
          id INTEGER PRIMARY KEY,
          area TEXT NOT NULL, day TEXT NOT NULL,
          transport TEXT NOT NULL, recipients INTEGER NOT NULL, items INTEGER NOT NULL,
          sent_at TEXT NOT NULL DEFAULT {NOW_SQL},
          UNIQUE(area, day)
        );
        "
        ),
        // ADR 028 amendment: which drafts a digest already carried, so late approvals go out as an update.
        "
        CREATE TABLE delivered_items (
          area TEXT NOT NULL, day TEXT NOT NULL,
          story_id INTEGER NOT NULL, writer_id TEXT NOT NULL,
          sent_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now')),
          PRIMARY KEY (area, day, story_id, writer_id)
        );
        "
        .to_string(),
        // ADR 028 amendment (feed v2): the game a `schedule` / `results` item reports, as JSON.
        "ALTER TABLE articles ADD COLUMN game_json TEXT;".to_string(),
        // ADR 033: uploads of the area's official YouTube channels, the ones matched to a story, and the stories
        // already searched for (a search costs quota: one per story).
        format!(
            "
        CREATE TABLE videos (
          id TEXT PRIMARY KEY,
          area TEXT NOT NULL, channel_id TEXT NOT NULL, channel_title TEXT,
          title TEXT NOT NULL, published_at TEXT NOT NULL,
          embeddable INTEGER,
          fetched_at TEXT NOT NULL DEFAULT {NOW_SQL}
        );
        CREATE INDEX idx_videos_area_published ON videos(area, published_at);
        CREATE TABLE story_videos (
          story_id INTEGER NOT NULL REFERENCES stories(id),
          video_id TEXT NOT NULL REFERENCES videos(id),
          score INTEGER NOT NULL,
          matched_at TEXT NOT NULL DEFAULT {NOW_SQL},
          PRIMARY KEY (story_id, video_id)
        );
        CREATE TABLE video_searches (
          story_id INTEGER PRIMARY KEY REFERENCES stories(id),
          results INTEGER NOT NULL,
          searched_at TEXT NOT NULL DEFAULT {NOW_SQL}
        );
        "
        ),
        // ADR 033 amendment: can the readers play a video (public, embeddable, not blocked in their country)?
        // Also for videos embedded in articles; replaces `videos.embeddable`, which ignored the country.
        format!(
            "
        CREATE TABLE video_checks (
          video_id TEXT PRIMARY KEY,
          playable INTEGER NOT NULL,
          checked_at TEXT NOT NULL DEFAULT {NOW_SQL}
        );
        ALTER TABLE videos DROP COLUMN embeddable;
        "
        ),
    ]
}

/// An evaluated article with what the daily selection needs (ADR 008, ADR 029).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judged {
    pub id: i64,
    pub score: u8,
    pub title: String,
    pub summary: Option<String>,
    pub category: String,
    pub when: Timestamp,
}

/// A recorded digest delivery (ADR 028).
#[derive(Debug, Clone, serde::Serialize)]
pub struct DeliveryRow {
    pub sent_at: String,
    pub transport: String,
    pub recipients: i64,
    pub items: i64,
}

/// Article states (docs/PLAN.md §8). `grouped`: covered by another article of its story.
pub mod state {
    pub const NEW: &str = "new";
    pub const PREFILTERED_OUT: &str = "prefiltered_out";
    pub const GROUPED: &str = "grouped";
    pub const EVALUATED: &str = "evaluated";
    pub const DISCARDED: &str = "discarded";
    pub const APPROVED: &str = "approved";
    pub const HAS_BODY: &str = "has_body";
    pub const HAS_FACTS: &str = "has_facts";
    pub const WRITTEN: &str = "written";
}

/// An article as the prefilter and the editor see it.
#[derive(Debug, Clone)]
pub struct Article {
    pub id: i64,
    pub story_id: i64,
    pub source: String,
    pub language: String,
    pub title: String,
    pub summary: Option<String>,
    /// `published_at`, or the fetch time when the feed gave no date.
    pub when: Timestamp,
}

/// An approved article waiting for its fact sheet (state `approved` or `has_body`).
#[derive(Debug, Clone)]
pub struct Approved {
    pub id: i64,
    pub story_id: i64,
    pub source: String,
    pub language: String,
    pub url: String,
    pub title: String,
    pub when: Timestamp,
    /// Stored by an earlier run that failed after the download.
    pub body: Option<String>,
    pub state: String,
}

/// A story ready for the writers: its fact sheet and the routed writers without a draft yet.
#[derive(Debug, Clone)]
pub struct ToWrite {
    pub article_id: i64,
    pub story_id: i64,
    pub title: String,
    pub url: String,
    pub source: String,
    pub writers: Vec<String>,
    pub sheet: String,
}

/// A stored draft with the fact sheet it was written from.
/// An upload of an official YouTube channel (ADR 033). `published_at` is RFC 3339 (UTC).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Video {
    pub id: String,
    pub channel_id: String,
    pub channel_title: Option<String>,
    pub title: String,
    pub published_at: String,
}

#[derive(Debug, Clone)]
pub struct DraftRow {
    pub story_id: i64,
    pub writer_id: String,
    pub file_path: String,
    pub verification: String,
    pub sheet: String,
    /// JSON of `verifier::Report`; absent until the draft is verified.
    pub report: Option<String>,
}

/// The editor's verdict on one article.
#[derive(Debug, Clone, PartialEq)]
pub struct Evaluation {
    pub model: String,
    pub score: u8,
    pub category: String,
    pub writers: Vec<String>,
    pub rumour: String,
    pub reason: String,
    pub prompt_version: String,
}

/// A story's reference title and its articles as (source, title).
pub type StoryGroup = (String, Vec<(String, String)>);

pub struct Db {
    conn: Connection,
}

/// Outcome of storing one listing item.
#[derive(Debug, PartialEq, Eq)]
pub enum Stored {
    /// URL already known: nothing written.
    Seen,
    /// New article that joined an existing story.
    Joined { article_id: i64, story_id: i64 },
    /// New article that opened a new story.
    NewStory { article_id: i64, story_id: i64 },
}

impl Db {
    /// Opens (creating parent dirs and the file if needed) and migrates.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .with_context(|| format!("cannot create {}", dir.display()))?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("cannot open database {}", path.display()))?;
        Self::init(conn)
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "foreign_keys", true)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        let mut db = Self { conn };
        db.migrate()?;
        Ok(db)
    }

    fn migrate(&mut self) -> Result<()> {
        let current: i64 = self
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))?;
        let current = usize::try_from(current)?;
        let all = migrations();
        anyhow::ensure!(
            current <= all.len(),
            "database schema v{current} is newer than this binary (v{})",
            all.len()
        );
        for (i, sql) in all.iter().enumerate().skip(current) {
            let tx = self.conn.transaction()?;
            tx.execute_batch(sql)
                .with_context(|| format!("migration {} failed", i + 1))?;
            tx.pragma_update(None, "user_version", i64::try_from(i + 1)?)?;
            tx.commit()?;
        }
        Ok(())
    }

    /// Stores a listing item as a `new` article (unless its normalised URL is known) and
    /// assigns it to a story: the story of the most similar title within `STORY_WINDOW`
    /// in the same area (ADR 007); else, with a `tagger`, the story sharing the most KB entities
    /// within `ENTITY_WINDOW` (`dedup::same_event`, ADR 013); else a new one.
    #[allow(dead_code)]
    pub fn store_item(
        &mut self,
        area: &str,
        item: &Item,
        tagger: Option<&Tagger>,
    ) -> Result<Stored> {
        self.store_item_as(area, item, tagger, false)
    }

    /// `store_item`, but an item with `own_story` never joins an existing story: the caller decides it by the
    /// source's configured kind (results = one finished game per item, ADR 032), not by its name or title.
    pub fn store_item_as(
        &mut self,
        area: &str,
        item: &Item,
        tagger: Option<&Tagger>,
        own_story: bool,
    ) -> Result<Stored> {
        let key = dedup::normalize_url(&item.url);
        let tx = self.conn.transaction()?;
        let known: Option<i64> = tx
            .query_row(
                "SELECT id FROM articles WHERE normalized_url = ?1",
                [&key],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = known {
            // Items stored before game data existed get it the next time the source lists them.
            if let Some(g) = &item.game {
                tx.execute(
                    "UPDATE articles SET game_json = ?2 WHERE id = ?1 AND game_json IS NULL",
                    params![id, serde_json::to_string(g)?],
                )?;
                tx.commit()?;
            }
            return Ok(Stored::Seen);
        }

        let when = item.published_at.unwrap_or_else(Timestamp::now);
        let from = fmt_ts(when - STORY_WINDOW);
        let to = fmt_ts(when + STORY_WINDOW);
        let tokens = dedup::title_tokens(&item.title);
        let date = when.in_tz("UTC").map(|z| z.date())?;
        let entities = tagger.map(|t| t.entities(&item.title, date));
        let near = when - ENTITY_WINDOW..=when + ENTITY_WINDOW;
        // Tier 1: title tokens (ADR 007). Tier 2, only when tier 1 finds nothing: KB entities.
        let mut best: Option<(usize, i64)> = None;
        let mut best_entities: Option<(usize, i64)> = None;
        {
            let mut stmt = tx.prepare_cached(
                "SELECT title, story_id, COALESCE(published_at, created_at) FROM articles
                 WHERE area = ?1 AND story_id IS NOT NULL
                   AND COALESCE(published_at, created_at) BETWEEN ?2 AND ?3",
            )?;
            let rows = stmt.query_map(params![area, from, to], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?;
            for row in rows {
                let (title, story_id, at) = row?;
                let other = dedup::title_tokens(&title);
                if dedup::similar_titles(&tokens, &other) {
                    let shared = tokens.intersection(&other).count();
                    if best.is_none_or(|(s, _)| shared > s) {
                        best = Some((shared, story_id));
                    }
                }
                if let (Some(t), Some(mine)) = (tagger, &entities)
                    && best.is_none()
                    && at.parse::<Timestamp>().is_ok_and(|at| near.contains(&at))
                    && let Some(shared) = dedup::same_event(mine, &t.entities(&title, date))
                    && best_entities.is_none_or(|(s, _)| shared > s)
                {
                    best_entities = Some((shared, story_id));
                }
            }
        }
        let best = best.or(best_entities);

        // A finished game is its own event (ADR 032): grouped with the game's preview story, it stayed
        // evaluated as `previews` and the box score was never seen by the editor.
        let (story_id, joined) = if own_story {
            tx.execute(
                "INSERT INTO stories (area, ref_title) VALUES (?1, ?2)",
                params![area, item.title],
            )?;
            (tx.last_insert_rowid(), false)
        } else {
            match best {
                Some((_, id)) => (id, true),
                None => {
                    tx.execute(
                        "INSERT INTO stories (area, ref_title) VALUES (?1, ?2)",
                        params![area, item.title],
                    )?;
                    (tx.last_insert_rowid(), false)
                }
            }
        };
        tx.execute(
            "INSERT INTO articles
               (area, url, normalized_url, source, language, title, summary, published_at, story_id, body, game_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                area,
                item.url,
                key,
                item.source,
                item.language,
                item.title,
                item.summary,
                item.published_at.map(fmt_ts),
                story_id,
                item.body,
                item.game.as_ref().map(serde_json::to_string).transpose()?
            ],
        )?;
        let article_id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(if joined {
            Stored::Joined {
                article_id,
                story_id,
            }
        } else {
            Stored::NewStory {
                article_id,
                story_id,
            }
        })
    }

    /// Stories of `area` with more than one article, newest first.
    pub fn multi_article_stories(&self, area: &str, limit: usize) -> Result<Vec<StoryGroup>> {
        let mut stmt = self.conn.prepare(
            "SELECT s.id, s.ref_title FROM stories s
             JOIN articles a ON a.story_id = s.id
             WHERE s.area = ?1
             GROUP BY s.id HAVING COUNT(*) > 1
             ORDER BY s.id DESC LIMIT ?2",
        )?;
        let stories: Vec<(i64, String)> = stmt
            .query_map(params![area, i64::try_from(limit)?], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut members = self
            .conn
            .prepare("SELECT source, title FROM articles WHERE story_id = ?1 ORDER BY id")?;
        stories
            .into_iter()
            .map(|(id, title)| {
                let arts = members
                    .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<rusqlite::Result<_>>()?;
                Ok((title, arts))
            })
            .collect()
    }
}

impl Db {
    /// Articles of `area` in state `new`, oldest first.
    pub fn new_articles(&self, area: &str) -> Result<Vec<Article>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, story_id, source, language, title, summary,
                    COALESCE(published_at, created_at)
             FROM articles WHERE area = ?1 AND state = ?2 AND story_id IS NOT NULL
             ORDER BY 7, id",
        )?;
        let rows = stmt.query_map([area, state::NEW], |r| {
            Ok((
                Article {
                    id: r.get(0)?,
                    story_id: r.get(1)?,
                    source: r.get(2)?,
                    language: r.get(3)?,
                    title: r.get(4)?,
                    summary: r.get(5)?,
                    when: Timestamp::UNIX_EPOCH,
                },
                r.get::<_, String>(6)?,
            ))
        })?;
        rows.map(|row| {
            let (mut a, when) = row?;
            a.when = when
                .parse()
                .with_context(|| format!("bad timestamp {when:?} on article {}", a.id))?;
            Ok(a)
        })
        .collect()
    }

    pub fn set_state(&self, article_id: i64, state: &str, reason: Option<&str>) -> Result<()> {
        self.conn.execute(
            "UPDATE articles SET state = ?2, skip_reason = ?3 WHERE id = ?1",
            params![article_id, state, reason],
        )?;
        Ok(())
    }

    /// The evaluated article of a story, if the editor already judged it.
    pub fn story_evaluation(&self, story_id: i64) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row(
                "SELECT e.article_id FROM evaluations e JOIN articles a ON a.id = e.article_id
                 WHERE a.story_id = ?1 LIMIT 1",
                [story_id],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Stores the evaluation and moves the article to `state`, atomically.
    pub fn save_evaluation(
        &mut self,
        article_id: i64,
        ev: &Evaluation,
        state: &str,
        reason: Option<&str>,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO evaluations
               (article_id, model, score, category, writers, rumour, reason, prompt_version)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                article_id,
                ev.model,
                ev.score,
                ev.category,
                serde_json::to_string(&ev.writers)?,
                ev.rumour,
                ev.reason,
                ev.prompt_version
            ],
        )?;
        tx.execute(
            "UPDATE articles SET state = ?2, skip_reason = ?3 WHERE id = ?1",
            params![article_id, state, reason],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Articles of `area` waiting for a slot (state `evaluated`) published at or after
    /// `not_before`, best score first (newest first on ties).
    pub fn waiting_candidates(&self, area: &str, not_before: Timestamp) -> Result<Vec<Judged>> {
        self.judged(
            "a.state = ?3 AND COALESCE(a.published_at, a.created_at) >= ?2",
            area,
            fmt_ts(not_before),
            state::EVALUATED,
        )
    }

    /// Story and chosen writers of an evaluated article.
    pub fn story_and_writers(&self, article_id: i64) -> Result<(i64, Vec<String>)> {
        let (story, writers): (i64, Option<String>) = self.conn.query_row(
            "SELECT a.story_id, e.writers FROM articles a JOIN evaluations e ON e.article_id = a.id
             WHERE a.id = ?1",
            [article_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let writers = writers.map_or_else(|| Ok(Vec::new()), |w| serde_json::from_str(&w))?;
        Ok((story, writers))
    }

    /// Articles of `area` approved at or after `since` (any later state), best score first.
    pub fn approved_after(&self, area: &str, since: Timestamp) -> Result<Vec<Judged>> {
        self.judged(
            "e.approved_at >= ?2 AND ?3 = ?3",
            area,
            fmt_ts(since),
            state::EVALUATED,
        )
    }

    fn judged(&self, filter: &str, area: &str, ts: String, st: &str) -> Result<Vec<Judged>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT a.id, e.score, a.title, a.summary, e.category, COALESCE(a.published_at, a.created_at)
             FROM articles a JOIN evaluations e ON e.article_id = a.id
             WHERE a.area = ?1 AND {filter}
             ORDER BY e.score DESC, COALESCE(a.published_at, a.created_at) DESC, a.id"
        ))?;
        let rows = stmt
            .query_map(params![area, ts, st], |r| {
                Ok((
                    Judged {
                        id: r.get(0)?,
                        score: r.get(1)?,
                        title: r.get(2)?,
                        summary: r.get(3)?,
                        category: r.get(4)?,
                        when: Timestamp::UNIX_EPOCH,
                    },
                    r.get::<_, String>(5)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.into_iter()
            .map(|(mut j, when)| {
                j.when = when
                    .parse()
                    .with_context(|| format!("bad timestamp {when:?} on article {}", j.id))?;
                Ok(j)
            })
            .collect()
    }

    /// Approved articles of `area` without a fact sheet, best score first.
    pub fn approved_articles(&self, area: &str) -> Result<Vec<Approved>> {
        let mut stmt = self.conn.prepare(
            "SELECT a.id, a.story_id, a.source, a.language, a.url, a.title,
                    COALESCE(a.published_at, a.created_at), a.body, a.state
             FROM articles a JOIN evaluations e ON e.article_id = a.id
             WHERE a.area = ?1 AND a.state IN (?2, ?3)
             ORDER BY e.score DESC, a.id",
        )?;
        let rows = stmt.query_map(params![area, state::APPROVED, state::HAS_BODY], |r| {
            Ok((
                Approved {
                    id: r.get(0)?,
                    story_id: r.get(1)?,
                    source: r.get(2)?,
                    language: r.get(3)?,
                    url: r.get(4)?,
                    title: r.get(5)?,
                    when: Timestamp::UNIX_EPOCH,
                    body: r.get(7)?,
                    state: r.get(8)?,
                },
                r.get::<_, String>(6)?,
            ))
        })?;
        rows.map(|row| {
            let (mut a, when) = row?;
            a.when = when
                .parse()
                .with_context(|| format!("bad timestamp {when:?} on article {}", a.id))?;
            Ok(a)
        })
        .collect()
    }

    /// Stores the extracted body and multimedia of an approved article (state `has_body`).
    /// `media_json` is a JSON array of `MediaItem` (images, YouTube, tweets).
    pub fn save_body(&self, article_id: i64, body: &str, media_json: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE articles SET body = ?2, state = ?3, media = ?4, error = NULL WHERE id = ?1",
            params![article_id, body, state::HAS_BODY, media_json],
        )?;
        Ok(())
    }

    /// Reads the multimedia JSON for an article.
    pub fn article_media(&self, article_id: i64) -> Result<String> {
        let media: String = self.conn.query_row(
            "SELECT COALESCE(media, '[]') FROM articles WHERE id = ?1",
            [article_id],
            |r| r.get(0),
        )?;
        Ok(media)
    }

    /// Records why a step failed; the state stays as it was so the next run retries.
    pub fn set_error(&self, article_id: i64, error: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE articles SET error = ?2 WHERE id = ?1",
            params![article_id, error],
        )?;
        Ok(())
    }

    /// Stores the fact sheet of a story (replacing an older one) and marks the article `has_facts`.
    pub fn save_fact_sheet(
        &mut self,
        story_id: i64,
        article_id: i64,
        model: &str,
        json: &str,
        entities: &str,
        dropped: usize,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO fact_sheets (story_id, model, json, entities, dropped_facts)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![story_id, model, json, entities, i64::try_from(dropped)?],
        )?;
        tx.execute(
            "UPDATE articles SET state = ?2, error = NULL WHERE id = ?1",
            params![article_id, state::HAS_FACTS],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Stories with a fact sheet, best score first, with the writers the editor chose.
    pub fn stories_to_write(&self, area: &str) -> Result<Vec<ToWrite>> {
        let mut stmt = self.conn.prepare(
            "SELECT a.id, a.story_id, a.title, a.url, a.source, e.writers, fs.json
             FROM articles a
             JOIN evaluations e ON e.article_id = a.id
             JOIN fact_sheets fs ON fs.story_id = a.story_id
             WHERE a.area = ?1 AND a.state IN (?2, ?3)
             ORDER BY e.score DESC, a.id",
        )?;
        let rows = stmt.query_map(params![area, state::HAS_FACTS, state::WRITTEN], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, String>(6)?,
            ))
        })?;
        rows.map(|row| {
            let (article_id, story_id, title, url, source, writers, sheet) = row?;
            let writers: Vec<String> = match writers {
                Some(w) => serde_json::from_str(&w)?,
                None => Vec::new(),
            };
            let done = self.draft_writers(story_id)?;
            Ok(ToWrite {
                article_id,
                story_id,
                title,
                url,
                source,
                writers: writers.into_iter().filter(|w| !done.contains(w)).collect(),
                sheet,
            })
        })
        .collect()
    }

    /// Distinct source names of the story's articles.
    pub fn story_sources(&self, story_id: i64) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT source FROM articles WHERE story_id = ?1 ORDER BY source")?;
        let rows = stmt.query_map([story_id], |r| r.get(0))?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    /// The editor's `(category, rumour)` for the story: the evaluation that won a daily slot, else the best one.
    pub fn story_label(&self, story_id: i64) -> Result<Option<(String, String)>> {
        self.conn
            .query_row(
                "SELECT e.category, COALESCE(e.rumour, 'none')
                 FROM evaluations e JOIN articles a ON a.id = e.article_id
                 WHERE a.story_id = ?1 AND e.category IS NOT NULL
                 ORDER BY e.approved_at IS NULL, e.score DESC, a.id
                 LIMIT 1",
                [story_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(Into::into)
    }

    /// The editor's score of the same evaluation [`Self::story_label`] reads.
    pub fn story_score(&self, story_id: i64) -> Result<Option<u8>> {
        self.conn
            .query_row(
                "SELECT e.score
                 FROM evaluations e JOIN articles a ON a.id = e.article_id
                 WHERE a.story_id = ?1 AND e.category IS NOT NULL AND e.score IS NOT NULL
                 ORDER BY e.approved_at IS NULL, e.score DESC, a.id
                 LIMIT 1",
                [story_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(Into::into)
    }

    /// What the story's source pages said about their media (`articles.media`), every article in id order.
    /// Rows that do not parse are skipped: the export then has fewer details, never wrong ones. Videos the readers
    /// cannot play are left out (ADR 033).
    pub fn story_media(&self, story_id: i64) -> Result<Vec<crate::fetcher::extract::MediaItem>> {
        let unplayable = self.unplayable_videos()?;
        let mut media = self.story_media_all(story_id)?;
        media.retain(|m| {
            m.kind != crate::fetcher::extract::MediaKind::YouTube
                || !crate::fetcher::extract::youtube_video_id(&m.url)
                    .is_some_and(|id| unplayable.contains(&id))
        });
        Ok(media)
    }

    /// `story_media` with the unplayable videos too: what the videos stage has to check.
    pub fn story_media_all(
        &self,
        story_id: i64,
    ) -> Result<Vec<crate::fetcher::extract::MediaItem>> {
        let mut stmt = self.conn.prepare(
            "SELECT media FROM articles WHERE story_id = ?1 AND media IS NOT NULL ORDER BY id",
        )?;
        let rows = stmt.query_map([story_id], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for json in rows {
            if let Ok(items) =
                serde_json::from_str::<Vec<crate::fetcher::extract::MediaItem>>(&json?)
            {
                out.extend(items);
            }
        }
        // Videos of the official channels matched to the story (ADR 033), best match first.
        let mut stmt = self.conn.prepare(
            "SELECT v.id, v.title, v.channel_title FROM story_videos sv JOIN videos v ON v.id = sv.video_id
             WHERE sv.story_id = ?1 ORDER BY sv.score DESC, v.published_at",
        )?;
        let rows = stmt.query_map([story_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        })?;
        for row in rows {
            let (id, title, channel) = row?;
            let known = out.iter().any(|m| {
                m.kind == crate::fetcher::extract::MediaKind::YouTube
                    && crate::fetcher::extract::youtube_video_id(&m.url).as_deref() == Some(&id)
            });
            if !known {
                out.push(crate::fetcher::extract::MediaItem {
                    kind: crate::fetcher::extract::MediaKind::YouTube,
                    url: format!("https://www.youtube.com/watch?v={id}"),
                    title: Some(title),
                    author: channel,
                    ..Default::default()
                });
            }
        }
        Ok(out)
    }

    /// Titles of the story's articles (the reference title first): what its videos are matched against.
    pub fn story_titles(&self, story_id: i64) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT ref_title FROM stories WHERE id = ?1
             UNION ALL SELECT title FROM articles WHERE story_id = ?1",
        )?;
        let rows = stmt.query_map([story_id], |r| r.get(0))?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    /// Stores channel uploads; a known video gets its current title.
    pub fn upsert_videos(&self, area: &str, videos: &[Video]) -> Result<usize> {
        let mut n = 0;
        for v in videos {
            n += self.conn.execute(
                "INSERT INTO videos (id, area, channel_id, channel_title, title, published_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(id) DO UPDATE SET title = excluded.title, channel_title = excluded.channel_title",
                params![v.id, area, v.channel_id, v.channel_title, v.title, v.published_at],
            )?;
        }
        Ok(n)
    }

    /// Videos of the area published in `[from, to)` (RFC 3339 strings compare in time order).
    pub fn videos_between(&self, area: &str, from: &str, to: &str) -> Result<Vec<Video>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, channel_id, channel_title, title, published_at FROM videos
             WHERE area = ?1 AND published_at >= ?2 AND published_at < ?3 ORDER BY published_at",
        )?;
        let rows = stmt.query_map(params![area, from, to], |r| {
            Ok(Video {
                id: r.get(0)?,
                channel_id: r.get(1)?,
                channel_title: r.get(2)?,
                title: r.get(3)?,
                published_at: r.get(4)?,
            })
        })?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    /// Stores whether the readers can play a video (the latest answer wins).
    pub fn record_video_check(&self, video_id: &str, playable: bool) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO video_checks (video_id, playable) VALUES (?1, ?2)",
            params![video_id, playable],
        )?;
        Ok(())
    }

    /// Ids of the videos last found unplayable for the readers.
    pub fn unplayable_videos(&self) -> Result<std::collections::HashSet<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT video_id FROM video_checks WHERE playable = 0")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    /// Removes a matched video from a story; returns whether it was linked.
    pub fn unlink_story_video(&self, story_id: i64, video_id: &str) -> Result<bool> {
        Ok(self.conn.execute(
            "DELETE FROM story_videos WHERE story_id = ?1 AND video_id = ?2",
            params![story_id, video_id],
        )? > 0)
    }

    /// Ids of the videos already matched to the story.
    pub fn story_video_ids(&self, story_id: i64) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT video_id FROM story_videos WHERE story_id = ?1")?;
        let rows = stmt.query_map([story_id], |r| r.get(0))?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    pub fn link_story_video(&self, story_id: i64, video_id: &str, score: usize) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO story_videos (story_id, video_id, score) VALUES (?1, ?2, ?3)",
            params![story_id, video_id, i64::try_from(score)?],
        )?;
        Ok(())
    }

    pub fn video_searched(&self, story_id: i64) -> Result<bool> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM video_searches WHERE story_id = ?1",
                [story_id],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    pub fn record_video_search(&self, story_id: i64, results: usize) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO video_searches (story_id, results) VALUES (?1, ?2)",
            params![story_id, i64::try_from(results)?],
        )?;
        Ok(())
    }

    /// The game JSON of every article of the area that carries one (`scheduled` and `final`).
    pub fn area_games(&self, area: &str) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT game_json FROM articles WHERE area = ?1 AND game_json IS NOT NULL ORDER BY id",
        )?;
        let rows = stmt.query_map([area], |r| r.get(0))?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    /// `(source, game JSON)` of the story's articles that carry game data, oldest first.
    pub fn story_games(&self, story_id: i64) -> Result<Vec<(String, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT source, game_json FROM articles
             WHERE story_id = ?1 AND game_json IS NOT NULL ORDER BY id",
        )?;
        let rows = stmt.query_map([story_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    fn draft_writers(&self, story_id: i64) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT writer_id FROM drafts WHERE story_id = ?1")?;
        let rows = stmt.query_map([story_id], |r| r.get(0))?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    /// Records a draft (verification `pending`) and marks the article `written`.
    pub fn save_draft(
        &self,
        article_id: i64,
        story_id: i64,
        writer_id: &str,
        model: &str,
        file_path: &str,
        seconds: f64,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO drafts (story_id, writer_id, model, file_path, verification, duration_s)
             VALUES (?1, ?2, ?3, ?4, 'pending', ?5)",
            params![story_id, writer_id, model, file_path, seconds],
        )?;
        self.conn.execute(
            "UPDATE articles SET state = ?2, error = NULL WHERE id = ?1",
            params![article_id, state::WRITTEN],
        )?;
        Ok(())
    }

    /// Drafts of the area (all, newest first) with their fact sheet; `pending_only` keeps `pending` ones.
    pub fn drafts_of_area(&self, area: &str, pending_only: bool) -> Result<Vec<DraftRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT d.story_id, d.writer_id, d.file_path, d.verification, fs.json, d.report
             FROM drafts d
             JOIN fact_sheets fs ON fs.story_id = d.story_id
             WHERE d.story_id IN (SELECT story_id FROM articles WHERE area = ?1)
               AND (?2 = 0 OR d.verification = 'pending')
             ORDER BY d.id DESC",
        )?;
        let rows = stmt.query_map(params![area, pending_only], |r| {
            Ok(DraftRow {
                story_id: r.get(0)?,
                writer_id: r.get(1)?,
                file_path: r.get(2)?,
                verification: r.get(3)?,
                sheet: r.get(4)?,
                report: r.get(5)?,
            })
        })?;
        rows.collect::<std::result::Result<_, _>>()
            .map_err(Into::into)
    }

    /// One draft with its fact sheet and the area of its story, whatever its status.
    pub fn draft(&self, story_id: i64, writer_id: &str) -> Result<Option<(String, DraftRow)>> {
        self.conn
            .query_row(
                "SELECT (SELECT area FROM articles WHERE story_id = d.story_id LIMIT 1),
                        d.story_id, d.writer_id, d.file_path, d.verification, fs.json, d.report
                 FROM drafts d
                 JOIN fact_sheets fs ON fs.story_id = d.story_id
                 WHERE d.story_id = ?1 AND d.writer_id = ?2",
                params![story_id, writer_id],
                |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                        DraftRow {
                            story_id: r.get(1)?,
                            writer_id: r.get(2)?,
                            file_path: r.get(3)?,
                            verification: r.get(4)?,
                            sheet: r.get(5)?,
                            report: r.get(6)?,
                        },
                    ))
                },
            )
            .optional()
            .map_err(Into::into)
    }

    /// Records that the digest of (`area`, `day`) was delivered (replaces an earlier record on `--force`).
    pub fn record_delivery(
        &self,
        area: &str,
        day: &str,
        transport: &str,
        recipients: usize,
        items: usize,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO deliveries (area, day, transport, recipients, items) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![area, day, transport, i64::try_from(recipients)?, i64::try_from(items)?],
        )?;
        Ok(())
    }

    /// Marks drafts as carried by a delivered digest.
    pub fn mark_delivered(&self, area: &str, day: &str, items: &[(i64, String)]) -> Result<()> {
        for (story, writer) in items {
            self.conn.execute(
                "INSERT OR REPLACE INTO delivered_items (area, day, story_id, writer_id) VALUES (?1, ?2, ?3, ?4)",
                params![area, day, story, writer],
            )?;
        }
        Ok(())
    }

    /// (story, writer) of the drafts already delivered for (`area`, `day`).
    pub fn delivered_items(
        &self,
        area: &str,
        day: &str,
    ) -> Result<std::collections::HashSet<(i64, String)>> {
        let mut stmt = self.conn.prepare(
            "SELECT story_id, writer_id FROM delivered_items WHERE area = ?1 AND day = ?2",
        )?;
        stmt.query_map(params![area, day], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()
            .map_err(Into::into)
    }

    /// The delivery of (`area`, `day`), if any.
    pub fn delivery(&self, area: &str, day: &str) -> Result<Option<DeliveryRow>> {
        self.conn
            .query_row(
                "SELECT sent_at, transport, recipients, items FROM deliveries WHERE area = ?1 AND day = ?2",
                params![area, day],
                |r| {
                    Ok(DeliveryRow {
                        sent_at: r.get(0)?,
                        transport: r.get(1)?,
                        recipients: r.get(2)?,
                        items: r.get(3)?,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }

    /// Changes only the status of a draft, keeping its attempts and stored report (manual approval, ADR 027).
    pub fn set_verification(
        &self,
        story_id: i64,
        writer_id: &str,
        verification: &str,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE drafts SET verification = ?3 WHERE story_id = ?1 AND writer_id = ?2",
            params![story_id, writer_id, verification],
        )?;
        Ok(())
    }

    /// Stores the outcome of the verification of a draft (`verified` | `needs_review`).
    pub fn save_verification(
        &self,
        story_id: i64,
        writer_id: &str,
        verification: &str,
        attempts: u32,
        report: &str,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE drafts SET verification = ?3, attempts = ?4, report = ?5
             WHERE story_id = ?1 AND writer_id = ?2",
            params![story_id, writer_id, verification, attempts, report],
        )?;
        Ok(())
    }

    /// Article counts of `area` per state, for the `run` summary.
    pub fn state_counts(&self, area: &str) -> Result<Vec<(String, usize)>> {
        let mut stmt = self.conn.prepare(
            "SELECT state, COUNT(*) FROM articles WHERE area = ?1 GROUP BY state ORDER BY state",
        )?;
        stmt.query_map([area], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as usize)))?
            .collect::<rusqlite::Result<_>>()
            .map_err(Into::into)
    }

    /// Draft counts of `area` per verification status.
    pub fn draft_counts(&self, area: &str) -> Result<Vec<(String, usize)>> {
        let mut stmt = self.conn.prepare(
            "SELECT d.verification, COUNT(*) FROM drafts d
             WHERE d.story_id IN (SELECT story_id FROM articles WHERE area = ?1)
             GROUP BY d.verification ORDER BY d.verification",
        )?;
        stmt.query_map([area], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as usize)))?
            .collect::<rusqlite::Result<_>>()
            .map_err(Into::into)
    }

    /// Test helper: the story's article comes from `source` and the editor gave it `category` / `rumour`.
    #[cfg(test)]
    pub fn test_label(
        &self,
        story_id: i64,
        source: &str,
        category: &str,
        rumour: &str,
    ) -> Result<()> {
        self.conn.execute(
            "UPDATE articles SET source = ?2 WHERE story_id = ?1",
            params![story_id, source],
        )?;
        self.conn.execute(
            "INSERT INTO evaluations (article_id, model, score, category, writers, rumour, approved_at)
             SELECT id, 'm', 8, ?2, '[]', ?3, '2026-12-11T06:00:00Z' FROM articles WHERE story_id = ?1",
            params![story_id, category, rumour],
        )?;
        Ok(())
    }

    /// Test helper: the stored game of every article of a story.
    #[cfg(test)]
    pub fn test_game(&self, story_id: i64, game_json: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE articles SET game_json = ?2 WHERE story_id = ?1",
            params![story_id, game_json],
        )?;
        Ok(())
    }

    /// Test helper: the stored media JSON of every article of a story.
    #[cfg(test)]
    pub fn test_media(&self, story_id: i64, media_json: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE articles SET media = ?2 WHERE story_id = ?1",
            params![story_id, media_json],
        )?;
        Ok(())
    }

    /// Test helper: a story with one article, a fact sheet and a draft in the given status.
    #[cfg(test)]
    pub fn test_insert_draft(
        &self,
        story_id: i64,
        writer: &str,
        file_path: &str,
        verification: &str,
    ) -> Result<()> {
        self.conn.execute(
            "INSERT INTO stories (id, area, ref_title) VALUES (?1, 'nba', 't')",
            [story_id],
        )?;
        self.conn.execute(
            "INSERT INTO articles (area, url, normalized_url, source, language, title, story_id)
             VALUES ('nba', ?1, ?1, 's', 'en', 't', ?2)",
            params![format!("https://x/{story_id}"), story_id],
        )?;
        self.conn.execute(
            "INSERT INTO fact_sheets (story_id, model, json) VALUES (?1, 'm', '{}')",
            [story_id],
        )?;
        self.conn.execute(
            "INSERT INTO drafts (story_id, writer_id, model, file_path, verification)
             VALUES (?1, ?2, 'm', ?3, ?4)",
            params![story_id, writer, file_path, verification],
        )?;
        Ok(())
    }

    pub fn approve(&self, article_id: i64) -> Result<()> {
        self.conn.execute(
            &format!("UPDATE evaluations SET approved_at = {NOW_SQL} WHERE article_id = ?1"),
            [article_id],
        )?;
        self.set_state(article_id, state::APPROVED, None)
    }
}

/// Story information for the kanban view.
#[derive(Debug, Clone, serde::Serialize)]
pub struct KanbanStory {
    pub story_id: i64,
    pub ref_title: String,
    pub created_at: String,
    pub article_count: usize,
    pub evaluation: Option<KanbanEvaluation>,
    pub fact_sheet: bool,
    pub drafts: Vec<KanbanDraft>,
    pub current_stage: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct KanbanEvaluation {
    pub article_id: i64,
    pub score: u8,
    pub category: String,
    pub rumour: String,
    pub reason: String,
    pub approved: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct KanbanDraft {
    pub writer_id: String,
    pub verification: String,
    pub attempts: u32,
}

impl Db {
    /// Returns all stories with their complete information for the kanban view.
    pub fn kanban_stories(&self, area: &str) -> Result<Vec<KanbanStory>> {
        let mut stories: Vec<KanbanStory> = Vec::new();

        // Get all stories for this area
        let mut stmt = self.conn.prepare(
            "SELECT s.id, s.ref_title, s.created_at,
                    (SELECT COUNT(*) FROM articles a WHERE a.story_id = s.id) as article_count
             FROM stories s
             JOIN articles a ON a.story_id = s.id
             WHERE s.area = ?1
             GROUP BY s.id
             ORDER BY s.created_at DESC
             LIMIT 50",
        )?;

        let story_rows: Vec<(i64, String, String, usize)> = stmt
            .query_map([area], |row| {
                let count: i64 = row.get(3)?;
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, count as usize))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        for (story_id, ref_title, created_at, article_count) in story_rows {
            // Get evaluation if exists
            let evaluation = self.get_kanban_evaluation(story_id)?;

            // Check if fact sheet exists
            let fact_sheet: bool = self.conn.query_row(
                "SELECT COUNT(*) FROM fact_sheets WHERE story_id = ?1",
                [story_id],
                |row| {
                    let count: i64 = row.get(0)?;
                    Ok(count > 0)
                },
            )?;

            // Get drafts
            let drafts = self.get_kanban_drafts(story_id)?;

            // Determine current stage
            let current_stage = if !drafts.is_empty() {
                "written".to_string()
            } else if fact_sheet {
                "fact_sheet".to_string()
            } else if let Some(eval) = &evaluation {
                if eval.approved {
                    "approved".to_string()
                } else {
                    "evaluated".to_string()
                }
            } else if article_count > 0 {
                "fetched".to_string()
            } else {
                "new".to_string()
            };

            stories.push(KanbanStory {
                story_id,
                ref_title,
                created_at,
                article_count,
                evaluation,
                fact_sheet,
                drafts,
                current_stage,
            });
        }

        Ok(stories)
    }

    fn get_kanban_evaluation(&self, story_id: i64) -> Result<Option<KanbanEvaluation>> {
        let mut stmt = self.conn.prepare(
            "SELECT e.article_id, e.score, e.category, e.rumour, e.reason,
                    e.approved_at
             FROM evaluations e
             JOIN articles a ON e.article_id = a.id
             WHERE a.story_id = ?1
             LIMIT 1",
        )?;

        let eval = stmt
            .query_row([story_id], |row| {
                let approved_at: Option<String> = row.get(5)?;
                Ok(KanbanEvaluation {
                    article_id: row.get(0)?,
                    score: row.get(1)?,
                    category: row.get(2)?,
                    rumour: row.get(3)?,
                    reason: row.get(4)?,
                    approved: approved_at.is_some(),
                })
            })
            .optional()?;

        Ok(eval)
    }

    fn get_kanban_drafts(&self, story_id: i64) -> Result<Vec<KanbanDraft>> {
        let mut stmt = self.conn.prepare(
            "SELECT writer_id, verification, attempts
             FROM drafts
             WHERE story_id = ?1
             ORDER BY writer_id",
        )?;

        let drafts = stmt
            .query_map([story_id], |row| {
                Ok(KanbanDraft {
                    writer_id: row.get(0)?,
                    verification: row.get(1)?,
                    attempts: row.get(2)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;

        Ok(drafts)
    }
}

fn fmt_ts(t: Timestamp) -> String {
    t.strftime(TS_FORMAT).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(url: &str, title: &str, published: &str) -> Item {
        Item {
            source: "Fixture".into(),
            language: "en".into(),
            url: url.into(),
            title: title.into(),
            summary: None,
            published_at: Some(published.parse().unwrap()),
            body_selector: None,
            body: None,
            game: None,
        }
    }

    #[test]
    fn deliveries_are_unique_per_area_and_day() {
        let db = Db::open_in_memory().unwrap();
        assert!(db.delivery("nba", "2026-12-11").unwrap().is_none());
        db.record_delivery("nba", "2026-12-11", "file", 2, 5)
            .unwrap();
        db.record_delivery("nba", "2026-12-11", "resend", 3, 6)
            .unwrap();
        let row = db.delivery("nba", "2026-12-11").unwrap().unwrap();
        assert_eq!(
            (row.transport.as_str(), row.recipients, row.items),
            ("resend", 3, 6)
        );
        assert!(db.delivery("nba", "2026-12-12").unwrap().is_none());
        db.mark_delivered(
            "nba",
            "2026-12-11",
            &[(1, "recap".into()), (2, "market".into())],
        )
        .unwrap();
        db.mark_delivered("nba", "2026-12-11", &[(1, "recap".into())])
            .unwrap();
        assert_eq!(db.delivered_items("nba", "2026-12-11").unwrap().len(), 2);
        assert!(db.delivered_items("nba", "2026-12-12").unwrap().is_empty());
    }

    #[test]
    fn migrations_are_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/news.db");
        drop(Db::open(&path).unwrap());
        let db = Db::open(&path).unwrap();
        let v: i64 = db
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v as usize, migrations().len());
    }

    #[test]
    fn same_url_is_stored_once() {
        let mut db = Db::open_in_memory().unwrap();
        let a = item(
            "https://www.x.com/a?utm_source=rss",
            "Kings fire Doug Christie",
            "2026-12-06T20:00:00Z",
        );
        let b = item(
            "https://x.com/a/",
            "Kings fire Doug Christie (updated)",
            "2026-12-06T21:00:00Z",
        );
        assert!(matches!(
            db.store_item("nba", &a, None).unwrap(),
            Stored::NewStory { .. }
        ));
        assert_eq!(db.store_item("nba", &b, None).unwrap(), Stored::Seen);
    }

    #[test]
    fn a_known_article_gets_its_game_once_when_listed_again() {
        use crate::fetcher::schedule::{Game, GameTeam};
        let mut db = Db::open_in_memory().unwrap();
        let mut a = item(
            "https://espn.com/g/1",
            "Final: A 1, B 0",
            "2026-12-06T20:00:00Z",
        );
        let Stored::NewStory { story_id, .. } = db.store_item("nba", &a, None).unwrap() else {
            panic!("new story expected");
        };
        assert!(db.story_games(story_id).unwrap().is_empty());
        let team = |n: &str, s| GameTeam {
            name: n.into(),
            abbr: None,
            score: Some(s),
            leader: None,
        };
        let mut g = Game {
            espn_game_id: "1".into(),
            date: "2026-12-06".into(),
            start_time_utc: "2026-12-07T00:30:00Z".into(),
            arena: None,
            city: None,
            status: "final".into(),
            home: team("A", 1),
            away: team("B", 0),
        };
        a.game = Some(g.clone());
        assert_eq!(db.store_item("nba", &a, None).unwrap(), Stored::Seen);
        g.espn_game_id = "2".into();
        a.game = Some(g);
        db.store_item("nba", &a, None).unwrap();
        let games = db.story_games(story_id).unwrap();
        assert_eq!(games.len(), 1);
        assert!(
            games[0].1.contains("\"espn_game_id\":\"1\""),
            "{}",
            games[0].1
        );
    }

    #[test]
    fn similar_titles_join_a_story_within_the_window() {
        let mut db = Db::open_in_memory().unwrap();
        let first = db
            .store_item(
                "nba",
                &item(
                    "https://a.com/1",
                    "Kings fire Doug Christie after 2-19 start",
                    "2026-12-06T20:00:00Z",
                ),
                None,
            )
            .unwrap();
        let Stored::NewStory { story_id, .. } = first else {
            panic!("{first:?}")
        };
        let second = db
            .store_item(
                "nba",
                &item(
                    "https://b.com/2",
                    "Source: Kings Fire Doug Christie After 2–19 Start to Season",
                    "2026-12-07T02:00:00Z",
                ),
                None,
            )
            .unwrap();
        assert!(matches!(second, Stored::Joined { story_id: s, .. } if s == story_id));
        // Same title three days later: a different story.
        let later = db
            .store_item(
                "nba",
                &item(
                    "https://c.com/3",
                    "Kings fire Doug Christie after 2-19 start",
                    "2026-12-10T20:00:00Z",
                ),
                None,
            )
            .unwrap();
        assert!(matches!(later, Stored::NewStory { .. }));
        // Other area: never grouped.
        let other = db
            .store_item(
                "wnba",
                &item(
                    "https://d.com/4",
                    "Kings fire Doug Christie after 2-19 start",
                    "2026-12-06T20:00:00Z",
                ),
                None,
            )
            .unwrap();
        assert!(matches!(other, Stored::NewStory { .. }));
        let groups = db.multi_article_stories("nba", 10).unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].1.len(), 2);
    }

    #[test]
    fn approved_article_gets_body_then_fact_sheet() {
        let mut db = Db::open_in_memory().unwrap();
        let now = Timestamp::now();
        let mut it = item(
            "https://a.com/1",
            "Kings fire Doug Christie",
            "2026-12-06T20:00:00Z",
        );
        it.published_at = Some(now);
        db.store_item("nba", &it, None).unwrap();
        let a = db.new_articles("nba").unwrap().remove(0);
        let ev = Evaluation {
            model: "m".into(),
            score: 8,
            category: "trades".into(),
            writers: vec!["recap".into(), "analyst".into()],
            rumour: "none".into(),
            reason: "r".into(),
            prompt_version: "v".into(),
        };
        db.save_evaluation(a.id, &ev, state::EVALUATED, None)
            .unwrap();
        assert!(db.approved_articles("nba").unwrap().is_empty());
        db.approve(a.id).unwrap();
        let todo = db.approved_articles("nba").unwrap();
        assert_eq!((todo.len(), todo[0].body.clone()), (1, None));
        db.save_body(a.id, "body text", "[]").unwrap();
        db.set_error(a.id, "boom").unwrap();
        let todo = db.approved_articles("nba").unwrap();
        assert_eq!(todo[0].body.as_deref(), Some("body text"));
        assert_eq!(todo[0].state, state::HAS_BODY);
        assert!(db.stories_to_write("nba").unwrap().is_empty());
        db.save_fact_sheet(a.story_id, a.id, "m", "{}", "[]", 2)
            .unwrap();
        assert!(db.approved_articles("nba").unwrap().is_empty());
        let w = db.stories_to_write("nba").unwrap();
        assert_eq!((w.len(), w[0].sheet.as_str()), (1, "{}"));
        assert_eq!(w[0].writers, ["recap", "analyst"]);
        db.save_draft(a.id, a.story_id, "recap", "m", "output/x.md", 1.0)
            .unwrap();
        let w = db.stories_to_write("nba").unwrap();
        assert_eq!(w[0].writers, ["analyst"]);
        // Manual approval (ADR 027) changes only the status: attempts and report stay.
        db.save_verification(a.story_id, "recap", "needs_review", 2, "{\"r\":1}")
            .unwrap();
        db.set_verification(a.story_id, "recap", "approved_manual")
            .unwrap();
        let (area, row) = db.draft(a.story_id, "recap").unwrap().unwrap();
        assert_eq!(
            (area.as_str(), row.verification.as_str()),
            ("nba", "approved_manual")
        );
        let (attempts, report): (u32, String) = db
            .conn
            .query_row(
                "SELECT attempts, report FROM drafts WHERE story_id = ?1",
                [a.story_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((attempts, report.as_str()), (2, "{\"r\":1}"));
        assert!(db.draft(a.story_id, "analyst").unwrap().is_none());
    }

    #[test]
    fn entity_tier_groups_the_same_game_across_languages() {
        let kb = crate::kb::Kb::load_from(
            Path::new("kb/relations.toml"),
            &[std::path::PathBuf::from("tests/fixtures/kb/demo")],
        )
        .unwrap();
        let tagger = Tagger::new(kb).unwrap();
        let mut db = Db::open_in_memory().unwrap();
        let mut store = |url: &str, title: &str, at: &str| {
            db.store_item("nba", &item(url, title, at), Some(&tagger))
                .unwrap()
        };
        let Stored::NewStory { story_id, .. } = store(
            "https://a.com/1",
            "Clippers stun Lakers at the buzzer",
            "2026-12-06T05:00:00Z",
        ) else {
            panic!()
        };
        // No shared title token, same two teams 15 h later: same story.
        let es = store(
            "https://b.com/2",
            "104-103: los Clippers sorprenden a los Lakers sobre la bocina",
            "2026-12-06T20:00:00Z",
        );
        assert!(
            matches!(es, Stored::Joined { story_id: s, .. } if s == story_id),
            "{es:?}"
        );
        // A player and his team are not enough.
        let solo = store(
            "https://c.com/3",
            "Ñandú Pérez, a la espera con los Lakers",
            "2026-12-06T21:00:00Z",
        );
        assert!(matches!(solo, Stored::NewStory { .. }), "{solo:?}");
        // Same teams 38 h after the last article (beyond ENTITY_WINDOW): the next game.
        let next = store(
            "https://d.com/4",
            "Lakers host Clippers again",
            "2026-12-08T11:00:00Z",
        );
        assert!(matches!(next, Stored::NewStory { .. }), "{next:?}");
    }

    #[test]
    fn box_scores_do_not_join_preview_stories() {
        // ADR 032: items of a results source create their own story, never join previews.
        let mut db = Db::open_in_memory().unwrap();
        // First: a preview is stored and evaluated.
        let Stored::NewStory { story_id, .. } = db
            .store_item(
                "nba",
                &item(
                    "https://a.com/1",
                    "Lakers at Clippers game preview",
                    "2026-12-06T20:00:00Z",
                ),
                None,
            )
            .unwrap()
        else {
            panic!()
        };
        // Mark it evaluated as previews.
        let a = db.new_articles("nba").unwrap().remove(0);
        let ev = Evaluation {
            model: "m".into(),
            score: 6,
            category: "previews".into(),
            writers: vec!["preview".into()],
            rumour: "none".into(),
            reason: "r".into(),
            prompt_version: "v".into(),
        };
        db.save_evaluation(a.id, &ev, state::EVALUATED, None)
            .unwrap();
        // Then: a box score with similar title arrives (same tokens as preview).
        let mut box_score_item = item(
            "https://b.com/2",
            "Lakers at Clippers game results, 110-105",
            "2026-12-06T23:00:00Z",
        );
        box_score_item.source = "Any Results Feed".into();
        // Without the flag the same headline joins the preview (similar tokens): the source kind decides, not its name.
        let mut plain = box_score_item.clone();
        plain.url = "https://c.com/3".into();
        assert!(matches!(
            db.store_item("nba", &plain, None).unwrap(),
            Stored::Joined { story_id: s, .. } if s == story_id
        ));
        let box_score = db
            .store_item_as("nba", &box_score_item, None, true)
            .unwrap();
        // Box score creates a new story, does not join the preview.
        assert!(
            matches!(box_score, Stored::NewStory { story_id: s, .. } if s != story_id),
            "{box_score:?}"
        );
    }

    #[test]
    fn evaluation_flow_and_daily_count() {
        let mut db = Db::open_in_memory().unwrap();
        let now = Timestamp::now();
        let mut it = item(
            "https://a.com/1",
            "Kings fire Doug Christie",
            "2026-12-06T20:00:00Z",
        );
        it.published_at = Some(now);
        db.store_item("nba", &it, None).unwrap();
        let arts = db.new_articles("nba").unwrap();
        assert_eq!(arts.len(), 1);
        let a = &arts[0];
        assert_eq!(db.story_evaluation(a.story_id).unwrap(), None);
        let ev = Evaluation {
            model: "m".into(),
            score: 8,
            category: "games".into(),
            writers: vec!["recap".into()],
            rumour: "none".into(),
            reason: "r".into(),
            prompt_version: "v".into(),
        };
        db.save_evaluation(a.id, &ev, state::EVALUATED, None)
            .unwrap();
        assert_eq!(db.story_evaluation(a.story_id).unwrap(), Some(a.id));
        assert!(db.new_articles("nba").unwrap().is_empty());
        let hour_ago = now - SignedDuration::from_hours(1);
        let waiting = db.waiting_candidates("nba", hour_ago).unwrap();
        assert_eq!(waiting.len(), 1);
        assert_eq!(
            (
                waiting[0].id,
                waiting[0].score,
                waiting[0].title.as_str(),
                waiting[0].category.as_str()
            ),
            (a.id, 8, "Kings fire Doug Christie", "games")
        );
        assert_eq!(
            db.story_and_writers(a.id).unwrap(),
            (a.story_id, vec!["recap".to_string()])
        );
        assert!(db.approved_after("nba", hour_ago).unwrap().is_empty());
        db.approve(a.id).unwrap();
        assert_eq!(db.approved_after("nba", hour_ago).unwrap().len(), 1);
        assert!(db.waiting_candidates("nba", hour_ago).unwrap().is_empty());
    }
}
