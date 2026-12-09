# 007 — Persistence and dedup: URL key, title-token story grouping

- **Date:** 2026-12-07
- **Status:** accepted

## Context
Phase 3 stores fetched listings (PLAN §8) and groups the same story across sources (PLAN §1 step 2).
PLAN asked for "title similarity, also cross-language using shared detected entities + 48 h window", but
entity detection needs the KB (Phase 5). Tuned on 155 real titles from the 5 NBA sources (2026-12-07).

## Decision
- **SQLite via `rusqlite` (bundled)**, file `data/news.db` (git-ignored), WAL, foreign keys on. Schema of PLAN §8
  as migration 1, tracked with `PRAGMA user_version`; a DB newer than the binary is an error.
  Timestamps are **TEXT `YYYY-MM-DDTHH:MM:SSZ` (UTC)** everywhere (defaults included) so they compare as text.
- **Article key = normalised URL** (`dedup::normalize_url`): no scheme, no `www.`, lowercase host, no fragment,
  no trailing `/`, no `utm_*`/`fbclid`/`gclid`/`mc_*`/`cmpid`/`ref`. Path case and other query params kept.
  A known key ⇒ the item is skipped (re-running `fetch` is a no-op).
- **Story grouping, deterministic, no LLM** (`dedup::similar_titles`): title tokens = accent-folded lowercase
  words of 4+ letters minus a small en/es stopword list, plus numbers except years (1900–2099).
  Same story ⇔ ≥ 3 shared tokens **and** shared/smaller-set ≥ 0.5, against articles of the same area dated
  within ±48 h (`published_at`, else `created_at`). Best match (most shared tokens) wins; else a new story.
- Cross-language grouping by **KB entities is deferred to Phase 5**; meanwhile names and scores already group
  some es/en pairs. Done in ADR 013 as a second tier (shared teams/entities, ±24 h) after this rule.

## Consequences
- On the sample: 16 correct groups, 0 wrong merges at these thresholds. 0.6 overlap missed obvious pairs
  (Kings/Christie in es); years caused the only false merge seen ("…temporada 2026-27" pieces), hence dropped.
- Known misses: different angles on the same game ("Gamethread", "Player Grades: X vs. Y"), synonyms
  ("fulminan" vs "despiden"), no stemming ("fire"/"fired"). A miss costs a duplicate candidate for the editor;
  a wrong merge would hide a story, so thresholds stay conservative.
- A story's `ref_title` is the first stored title.
