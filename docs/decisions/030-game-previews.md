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
- Source is the existing RSS/HTML articles only. The planned NBA.com calendar source is **dropped**: `www.nba.com`
  and `cdn.nba.com` answer automated requests with 403 (including `robots.txt`), and circumventing that is not an
  option (ADR 009). Kick-off time/venue therefore appear only when an article states them.
- No code change for dates: `facts.rs` already accepts an `event_date` up to 48 h after publication.

## Consequences
- Preview volume depends on what the feeds publish; the daily cap (`max_stories_per_day`) is still shared by all
  formats, with no per-format quota yet.
- Editor and writer quality for previews is unmeasured: add labelled cases to `tests/eval/nba/editor.toml` and run
  `evaluate --labelled` (needs Ollama) before trusting it.
- ADRs of the `semantic-dedup` and `box-scores` branches become 031 and 032.
