# 031 — Game chronicles from the ESPN box score

- **Date:** 2026-12-20
- **Status:** accepted (observe the first morning runs)
- **Related:** ADR 030 (previews, same endpoint), ADR 009 (NBA.com terms), ADR 008 (editor), ADR 017 (verification A)

## Context
The analysis runs at 07:30 Madrid, when the previous NBA night is over. The digest should carry a chronicle of every
game of that day, not only those an outlet happened to write about. Prose recaps (SI) are also the weak point of the
pipeline: the Klay Thompson error of 2026-12-18 started in a sentence of an article ("45/50 shooting splits").
NBA.com (`/games`, `cdn.nba.com`) answers bots with 403, so the `box-scores` worktree (NBA.com `__NEXT_DATA__`) cannot
run; ESPN's site API, already used for previews, has the final box score.

## Decision
- New source kind `results` (`src/fetcher/schedule.rs`, `fetch_results`): same scoreboard URL as the previews. For the
  US days `now − 8 h` and `now − 32 h` it lists `post` games that started within the last 36 h, then reads
  `/summary?event=<id>` once per game (about 5–15 requests a morning, identified User-Agent, read-only).
- Item: title `Final: <winner> <score>, <loser> <score>`, URL `https://www.espn.com/nba/boxscore/_/gameId/<id>`
  (distinct from the Gamecast URL of the preview, which is how a game is stored once per format), body built only from
  the feed: score and status (OT), venue, attendance, points per period, records, team totals, and the top 6 scorers
  of each team with points, rebounds, assists, steals/blocks (≥ 2), field goals, three-pointers, free throws and
  minutes. Every ratio is written "x of y" (never "5-12"); players who did not play are left out. Nothing is computed.
- Routing: `games` → `recap`. The editor instructions say a "Final: …" item is never routine/discard (score 8, 9–10 for
  exceptional lines); two labelled cases were added to `tests/eval/nba/editor.toml`.
- Quota: `extra_daily_quota = { previews = 5, games = 8 }`: game stories get their own cap on top of the 5 general
  stories (any `games` story, from any source, counts against it).
- Same game, several articles: the story groups them (ADR 013) and the editor takes the longest summary as the
  representative, which is the box-score item; a later SI recap of that game is `grouped`, not duplicated.

## Consequences
- The facts of a chronicle are structured numbers, so the verifier can be strict; narrative colour (quotes, why a game
  turned) is absent unless another article of the story is chosen. That is the price of zero invention.
- The run gets longer: up to 8 more stories (facts ≈ 5 min each, then write and verify). The digest timer is 08:30 and
  late approvals go out as an update (11:30); lower `games` if the morning run does not finish in time.
- Undocumented API (ADR 030 caveat); if ESPN objects set the source `active = false`.
- Supersedes the NBA.com-based `box-scores` worktree for NBA stats.

## Amendment 2027-01-01 — team totals in two sentences
The single totals line of each team was 200–229 characters, over the 200 a fact's evidence may have (ADR 005): the model
copied it cut and the fact was dropped as not literal (15 times in 39 games). `schedule::team_totals` now writes
"<team> team shooting: …" and "<team> team totals: …" (up to ~145 characters); a test checks every line of the item.
Checked with the real model on one game (story 1219, in a copy): 18 S facts as before, none dropped, no player lost, and
the shooting of both teams instead of one. The model did not pick the second line (rebounds, assists…) that time.
