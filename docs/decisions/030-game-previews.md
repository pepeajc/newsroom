# 030 — Game previews (RSS only)

- **Date:** 2026-12-18
- **Status:** accepted
- **Related:** ADR 008 (editor), ADR 016 (writers), ADR 028 (digest sections)

## Context
The daily digest should carry three formats: news, game recaps and game previews. Recaps (`recap`) and news
(`market`, `analyst`) existed; previews did not, and the `games` category excluded them on purpose.

## Decision
- New category `previews` (a game still to be played: matchup, form, confirmed absences, stakes; not picks,
  predictions or listings) routed to a new writer `preview` (section "Previas" in the digest).
- The writer uses the same zero-invention contract as every other: only the fact sheet (S) and KB cards (K). Its
  skill forbids predicting or hinting at a result and keeps "doubtful" from becoming "out".
- Sources: the existing RSS/HTML articles **plus a game calendar** from the ESPN scoreboard
  (`kind = "schedule"`, `src/fetcher/schedule.rs`): one item per game that starts within 48 h, whose body is built
  only from the feed's fields (teams, UTC time and the feed's own time text, venue, overall/home/road records,
  broadcast channels). Odds in the payload are ignored. The item has `published_at = now`, the Gamecast link as URL
  (so a game is stored once) and goes through the normal editor → facts → writer → verifier chain.
- The NBA.com calendar originally planned is **not used**: `www.nba.com` and `cdn.nba.com` answer automated
  requests with 403 (even `robots.txt`) and circumventing that is not an option (ADR 009).
- Caveat to review: `site.api.espn.com` is an undocumented API with no published terms and no readable
  `robots.txt` (403, treated as "no restrictions" by `Http`). Use is read-only, 3 requests per fetch (one per ESPN day, US calendar, like the website's own `getUpcomingGames`), with our
  identified User-Agent; deactivate the source (`active = false`) if ESPN objects.
- Quota: `[general] extra_daily_quota = { previews = 5 }` gives a category its own daily cap **on top of**
  `max_stories_per_day` (5 stories + 5 previews); those categories never use the general slots. The editor's daily
  selection counts today's approvals per category and runs the duplicate guard (ADR 029) in each pool.
- No code change for dates: `facts.rs` already accepts an `event_date` up to 48 h after publication.

## Consequences
- Preview volume depends on what the feeds publish; the general cap (`max_stories_per_day`) is shared by all other
  formats, (only previews have their own quota).
- Editor and writer quality for previews is unmeasured: add labelled cases to `tests/eval/nba/editor.toml` and run
  `evaluate --labelled` (needs Ollama) before trusting it.
- The ADRs of the unmerged `semantic-dedup` and `box-scores` branches must be renumbered when merged (031 is game chronicles).

## Amendment (2026-12-23): previews actually reach the selection
- Observed 2026-12-19..23: one preview delivered in five days. Two causes in `data/news.db`: (1) the editor scored
  every scoreboard preview 4–6, under the area's `relevance_threshold = 7`; (2) each new scoreboard item joined an
  older story of the same teams (story 572 held 15 articles, e.g. 76ers–Hornets with Blazers–Nets) that had already
  been evaluated, so the new preview was never judged.
- Fix (1): `[general] category_threshold = { previews = 5 }` replaces `relevance_threshold` for that category
  (`AreaGeneral::threshold_for`, validated: routable category, 1..=10). The quota of 5 still caps the volume.
- Fix (2): items of a `kind = "schedule"` source create their own story, like `results` (ADR 032): the source kind
  decides in `main.rs`, `db::store_item_as(own_story)`.
