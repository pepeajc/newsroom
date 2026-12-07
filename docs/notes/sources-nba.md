# NBA sources — findings

First survey 2026-12-06, re-checked and selected 2026-12-07 (Phase 2), UA `LocalNewsroom/0.1 (internal use)`.
robots.txt allows our UA on article and RSS paths of every **selected** source (the fetcher checks it at runtime
anyway). Their `Disallow: /` lines target specific (mostly AI) crawlers. Config: `config/areas/nba/sources.toml`.
Debug a source with `cargo run -- fetch --area nba --dry-run --bodies 3 --full-body`.

## Selected (active)

| Source | Lang | Feed | Body extraction | Notes |
|---|---|---|---|---|
| Mundo Deportivo | es | `https://www.mundodeportivo.com/rss/baloncesto/nba.xml` (~100 items) | JSON-LD `articleBody` | Clean full text, one paragraph. EFE-style recaps with full box scores. Titles carry leading whitespace (cleaned). |
| Marca | es | `https://www.marca.com/rss/baloncesto/nba.xml` (50 items) | JSON-LD `articleBody` | Clean, one paragraph. **Do not use** `e00-marca.uecdn.es/rss/...`: stale since 2026-11-07. |
| ESPN | en | `https://www.espn.com/espn/rss/nba/news` (~16 items) | `div.article-body p` | No JSON-LD body. On 2026-12-06 the feed returned ESPN Deportes (Spanish, geo) items; on 2026-12-07 it returned English `/nba/story/` items → `language = "en"`. Watch for this flipping back. Feed also carries some betting stories (`/espn/betting/`). |
| Yahoo Sports | en | `https://sports.yahoo.com/nba/rss/` (50 items) | `div.content-body > p, div.content-body > h2` | No JSON-LD body. Direct children only: nested `h2`/`p` are gallery/video modules ("See the coolest sneakers…") and tweet embeds. List articles use the `h2` as section titles (team names), so they are kept. Some items are USA TODAY syndication (last line says so). |

## Rejected

| Source | Why |
|---|---|
| AS | Old feed `as.com/rss/baloncesto/nba.xml` is stale (2022 items). New feed `feeds.as.com/mrss-s/pages/as/site/as.com/section/baloncesto/subsection/nba/` is fresh but **robots.txt of feeds.as.com disallows us**, and current article pages return **403** to our UA. |
| CBS Sports | HTTP 406 after the first article request (anti-bot). Feed mixes betting promos. |
| NBA.com | 403. |
| HoopsHype | 402. |

## Extraction lessons
- Try JSON-LD `articleBody` first (longest one on the page), then `body_selector`, then the automatic heuristic.
- Strip embedded social posts (tweet/Instagram blockquotes, `tweet-wrapper`) before building S: the CBS
  Klay Thompson article embedded a 2016 tweet ("43 PTS tonight") that the facts model attributed to the current
  game (see `benchmarks.md`, finding 7). The extractor always strips them (ADR 006).
- Prefer child combinators (`>`) in selectors when a site nests promo modules inside the article container.
