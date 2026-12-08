# 009 — KB data sources (import and roster validation)

- **Date:** 2026-12-08
- **Status:** accepted

## Context
Phase 5 needs ~30 team, ~30 coach and hundreds of player cards (PLAN §5). Writing them by hand is not
viable, and their weak point is the current team after trades. We need one structured import source with a
licence that allows reuse, and one way to detect stale rosters. Plan and candidates: `docs/notes/phase5-plan.md`.
Terms read on 2026-12-08.

## Decision
- **Import from Wikidata** (structured data is CC0, "released into the public domain"). One SPARQL query to
  `query.wikidata.org/sparql`, run by hand (`scripts/kb/`), never in the daily pipeline. Query service limits:
  60 s per query, 60 s of processing per minute per client, 5 parallel queries per IP, 429 beyond that.
  Wikimedia's User-Agent policy requires `<client>/<version> (<contact>) <library>/<version>`, with a URL or
  e-mail as contact; generic or browser UAs get 403. Contact = the repository URL (no e-mail).
- **Roster validation against NBA.com only**, compare-only: fetch the 30 public team pages (`/team/…`,
  allowed by robots.txt) through our fetcher (per-host rate limit, robots.txt), about once a week, read the
  names, and write a private mismatch report to `kb/_proposals/`. No roster data is copied into cards, stored
  or republished; cards are only changed by a human. NBA.com's Terms of Use (updated 2026-07-13) contain no
  clause on automated access; §1 allows downloading material "for your personal, noncommercial use" and
  forbids reproducing or republishing "Basketball Content"; §9 limits statistics to news reporting or
  "private, non-commercial purposes". Our use stays inside that.
- **ESPN dropped as fallback.** The Disney Terms of Use that cover ESPN (updated 2024-05-24) §2.B(x) forbid
  accessing the products "using a robot, spider, script, or other automated means", "data mining or web
  scraping", with an exception only for public search engines. robots.txt allowing the path does not change it.
- If NBA.com changes its terms or starts blocking us, roster validation is done by hand (or with
  balldontlie's free API after reading its terms); the KB still works without it.

## Amendment 2026-12-08 — current head coaches from NBA.com
When the 30 coach cards were built, Wikidata's current head coach was stale for 9 of 30 teams (CHI, DAL,
MEM, MIL, NOP, ORL, POR, SAC, WAS). The user decided to take **only the current head coach's name** from the
NBA.com team page (`HEADCOACH` / `coaches` in the page data) for all 30 coach cards, cited per card as
`[source: NBA.com team page <url>, checked <date>]`. Everything else on a coach card (Wikidata id, nationality,
birth date, start date) still comes from Wikidata; when Wikidata's coach differs from NBA.com, `since` is left
empty rather than guessed.

## Amendment 2026-12-08 (2) — current player team from NBA.com rosters
Wikidata cannot give a player's current team (P54 stints often have no end date). The user decided that the
**current team of each player** (`plays_for`, no `since`) is taken from the NBA.com roster on each team page,
cited as `[source: NBA.com roster page <url>, checked <date>]`; identity fields still come from Wikidata.
This replaces "rosters stay compare-only" for the initial load; later changes (trades) are still only
reported by the roster check, never applied automatically. Details: ADR 011.

## Alternatives considered
- Basketball-Reference: terms restrict automated extraction and reuse.
- stats.nba.com / NBA.com `/api/`: undocumented, disallowed by robots.txt.
- ESPN pages or hidden JSON API: forbidden by the Disney terms (above).
- Wikipedia text: CC BY-SA (share-alike on our cards); Kaggle datasets: mixed licences, stale.

## Consequences
- Cards can be generated from Wikidata and committed without licence constraints; facts still need a source
  line (`[source: Wikidata Qxxx]`).
- Wikidata's current team can lag after a trade: the NBA.com comparison and the S-beats-K rule (PLAN §5)
  cover it, and every mismatch ends in `_proposals/` for a human.
- Roster-check config must name NBA.com only; adding another site requires reading its terms first.
