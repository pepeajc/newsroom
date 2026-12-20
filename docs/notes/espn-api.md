# ESPN site API (game calendar) and the sister website

Used by `kind = "schedule"` sources (`src/fetcher/schedule.rs`, ADR 030). Reference implementation: the website
project `~/Escritorio/Proyectos/cms-contentful-app` (mundonba.com, Next.js + Contentful), folder
`lib/api/espnAPI/` — read it before touching anything ESPN-related; it already solved most quirks.

## Endpoint
`GET https://site.api.espn.com/apis/site/v2/sports/basketball/nba/scoreboard?dates=YYYYMMDD`
- Undocumented, no published terms, `robots.txt` of the host answers 403 (our `Http` treats 4xx as "no
  restrictions"). Read-only, one request per day asked, our identified User-Agent. Switch the source off
  (`active = false`) if ESPN objects. `www.nba.com` / `cdn.nba.com` answer 403 to bots: unusable (ADR 009/030).
- `dates=` is the **US calendar day**, not UTC. The site asks 3 days starting `now − 8 h` so the evening still being
  played in the US is not skipped; `schedule::dates` does the same (`−8 h`, `+16 h`, `+40 h`). ESPN no longer
  accepts date ranges: one request per day.
- The site adds `lang=es&region=es` (Spanish labels); we keep English (source `language = "en"`, the pipeline writes
  Spanish).

## Fields we read (all of them go into the item body, nothing is computed)
`events[].id/date` (ISO without seconds, e.g. `2026-12-19T23:00Z`), `links[0].href` (Gamecast, used as the item
URL), `status.type.state` (`pre` = not started; `in`/`post` are skipped) and `.detail`, `competitions[0].venue`
(`fullName`, `address.city/state`), `.competitors[]` (`homeAway`, `team.displayName`, `records[]` with types
`total`/`home`/`road`), `.broadcasts[].names`.

## Finished games (chronicles, ADR 031)
`kind = "results"` reads the same scoreboard for the US days `now − 8 h` and `now − 32 h`, keeps `status.type.state ==
post` games that started in the last 36 h, and asks `GET .../basketball/nba/summary?event=<id>` for each. Fields used:
`header.competitions[0]` (`status`, `date`, `competitors[].score/linescores/record`), `gameInfo.venue/attendance`,
`boxscore.teams[].statistics[]` (`fieldGoalsMade-fieldGoalsAttempted`, `…Pct`, rebounds, assists, …) and
`boxscore.players[].statistics[0]` (`keys` + each athlete's `stats`; `didNotPlay` skipped). The page is ~400 KB; the
fixture `tests/fixtures/fetcher/summary.json` keeps only those fields. Ignored: odds, win probability, plays, news,
the free-text `article`.

## Deliberately not used
- Odds / betting lines in the payload (area excludes betting content).
- The site's `getGamePrediction` (ESPN BPI win probability, from `/summary?event=`): the preview writer must never
  predict or hint at a result (`game_preview.md` skill).

## Other endpoints the website uses (candidates for richer previews)
`/teams/<id>/schedule`, `/teams/<id>/roster`, `/news?team=<id>`, `/standings` (under `apis/v2/`), `/summary?event=`
(boxscore, team stats), `sports.core.api.espn.com/v2/.../teams/<id>/statistics`,
`site.web.api.espn.com/apis/common/v3/.../athletes/<id>/stats`. Each would need the same zero-invention treatment
(facts from the feed only) and a review of its terms.

## How the website consumes our export (`newsroom export`, ADR 028 amendment)
`blogPage` entries: `slug` (last segment), `section`, `title`, `subtitle`, `image`, `bodyContent` (rich text),
`readingTime` (1–60 min, ~200 words/min), `teamsWidget` (the two full team names; a match chronicle is linked to
its game by both names + `creationDate` within 48 h of the game day) and embeds (`embedType` `twitter`/`youtube`).
Our export already carries `slug`, `reading_time_min` and `embeds` in those shapes; `section` and `teamsWidget`
are not produced yet (see `docs/content-model.md` and `docs/cronicas-partido.md` in that project).
