# Phase 5 plan — NBA knowledge base

> **Status: CLOSED** (Phase 5 done, 2026-12-08; ADRs 009–013). Kept as the historical step-by-step plan;
> the current state lives in `docs/STATUS.md`.

Agreed with the user on 2026-12-07. Design: `docs/PLAN.md` §5. Data sources: **ADR 009**; card format and
matching: **ADR 010**. Progress: steps 1–7 done (2026-12-08).

## Data sources (agreed)
- **Import: Wikidata** (CC0, official SPARQL endpoint / dumps, no scraping). Gives name, en/es labels and
  aliases, birth date, nationality, position, teams with start/end dates, NBA.com and Basketball-Reference ids.
  Weak point: current team can lag after a trade.
- **Validation of active rosters: NBA.com only** (ESPN dropped on 2026-12-08: the Disney terms forbid
  automated access, ADR 009). Compare only — never copy data into
  cards, never edit cards. Checked 2026-12-07 with our UA:
  - NBA.com `https://www.nba.com/team/<team_id>/<slug>` → 200; robots.txt allows `/team/` (disallows `/api/`,
    `/stats/events/`, `/<team>/node/`). Roster in the page's `__NEXT_DATA__` JSON (`"roster":[…]`), accented
    names ("Luka Dončić"). Earlier 403s were on other paths.
  - ~~ESPN~~ `https://www.espn.com/nba/team/roster/_/name/<abbr>`: technically reachable, but not usable (terms).
- Rejected: Basketball-Reference (terms restrict automated extraction/reuse), stats.nba.com API (undocumented,
  `/api/` disallowed), ESPN hidden JSON API (no clear licence), Wikipedia text (CC BY-SA), Kaggle (mixed
  licences, stale). balldontlie (free API key) kept as an option if Wikidata's current team is too stale.
- The Claude-in-Chrome extension is not part of the pipeline (needs the user's browser and presence); at most
  for one-off manual checks.

## Steps
1. ✅ **Terms of use**: read NBA.com and ESPN terms (web fetch) for the compare-only use; confirm Wikidata CC0 /
   query service usage policy (UA, rate). If one site forbids it, keep the other. Write ADR 009.
2. ✅ **Card format + `src/kb.rs`**: parse `+++` TOML front matter (`deny_unknown_fields`), kinds team / player /
   coach, relations with `since`/`until`, `kb/relations.toml` kinds and inverses. Team cards get optional
   `roster_url` (validation only). Fixtures in `tests/fixtures/kb/`.
3. ✅ **`kb validate`**: unique ids, relation targets exist, alias duplicated across cards, overlapping validity
   (a player on two teams at once), unknown relation kinds.
4. ✅ **Alias index** (Aho-Corasick, `dedup::fold`, whole words): name + aliases + nicknames; ambiguous aliases
   only with context. **`kb search "<text>"`** prints entities and 1–2 hop relations valid on a date.
5. ✅ **Teams**: 30 cards (generated skeleton + manual review of aliases in es/en, ambiguous ones like "LA").
   Coaches: 30, by hand or from Wikidata.
   Done 2026-12-08: teams from Wikidata (id, conference via division) + NBA.com `roster_url`; aliases reviewed
   by hand (cities, most 3-letter codes and common-word nicknames — Nets, Heat, Magic, Thunder, Bucks, Spurs —
   are `ambiguous_aliases`). Coaches: names from NBA.com (ADR 009 amendment, Wikidata stale for 9 teams),
   other fields from Wikidata; common surnames ambiguous. Sean Sweeney has no reliable Wikidata item.
   Known gap: two ambiguous terms for the same single entity ("Bucks de Jenkins", "Spurs … San Antonio") do not
   support each other; player cards will add most of the missing context.
6. ✅ **Import** (done 2026-12-08, ADR 011): `scripts/kb/nba_players.py` reads the 30 NBA.com rosters
   (`roster_url`) and joins Wikidata on the NBA.com player id (P3647) → `data/kb-import/nba-players-<date>.json`;
   `kb import --area nba <file.json> [--dry-run]` writes new cards, never edits existing ones, reports diffs,
   shared aliases and review notes to `kb/_proposals/nba/import-<date>.md`. All 525 current players imported
   (all matched on Wikidata). JSON instead of CSV (lists map 1:1 to cards). Surnames always ambiguous.
   Pending by hand: nicknames/acronyms listed in the report (Greek Freak, Wemby, SGA, KAT…), 3 conflicting
   birth dates, ~220 cards without position.
7. ✅ **`kb check-rosters --area nba`** (done 2026-12-08, ADR 012): fetch the 30 roster pages through the fetcher (robots.txt, per-host rate
   limit), extract names via area config (e.g. `[kb.roster_check]`: JSON location + name field per source,
   no NBA in src/), match with fold + aliases, report to `kb/_proposals/nba/rosters-<date>.md`:
   team mismatch, roster player without card, card active on a team that no longer lists them.
   Later: weekly inside `run` (Phase 8).
   Done as `[kb.roster_check]` in `area.toml` (allowed hosts, JSON selector, lists with JSON Pointer, name
   field, value filter, relation). First run: 30/30 pages, 525 players + 30 head coaches, no differences
   (interim head coaches need `Interim Head Coach` in the filter).
8. ✅ **Cross-language story merge** by shared KB entities (done 2026-12-09, ADR 013): second tier in
   `Db::store_item` after the token rule, same story ⇔ ≥ 2 shared teams or ≥ 3 shared entities within ±24 h;
   leftover ambiguous terms confirm each other in `AliasIndex::scan`. Replay of 236 titles: 8 new merges, all
   right, 2 across languages. The Ayesha Curry item is **not** grouped with the ESPN report (same language,
   only {Warriors, Curry} shared: not safe); the editor eval scores items one by one, so it is unchanged.
9. Tests, clippy, PLAN §5 / STATUS / AGENTS module map, commit.
