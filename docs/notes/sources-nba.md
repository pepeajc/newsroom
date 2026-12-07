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
| ESPN | en | `https://www.espn.com/espn/rss/nba/news` (~16 items) + `url_contains = "/nba/story/"` | `div.article-body p` | No JSON-LD body. The feed **flips** between English (`/nba/story/`) and ESPN Deportes (`/basquetbol/…`) items, even within the same day (seen 2026-12-06, -07). Spanish links returned 404 once the feed flipped back, so only English stories are kept; a Spanish-flavoured fetch yields 0 items. The filter also drops betting stories (`/espn/betting/`). |
| Yahoo Sports | en | `https://sports.yahoo.com/nba/rss/` (50 items) | `div.content-body > p, div.content-body > h2` | No JSON-LD body. Direct children only: nested `h2`/`p` are gallery/video modules ("See the coolest sneakers…") and tweet embeds. List articles use the `h2` as section titles (team names), so they are kept. Some items are USA TODAY syndication (last line says so). |
| Sports Illustrated | en | `https://www.si.com/feed` (site-wide, ~90 items) + `url_contains = "/nba/"` (~15 items) | `div.article-content p, div.article-content h2` | No NBA-only feed (`/nba/feed`, `/nba/rss` → 404). No JSON-LD body. Most items are team sites (`/nba/<team>/onsi/…`), opinion-heavy ("winners and losers"). Links carry `?utm_source=RSS` (strip in Phase 3 URL normalisation). Tables come out one cell per paragraph (faithful but noisy). |

## Rejected

| Source | Why |
|---|---|
| AS | Old feed `as.com/rss/baloncesto/nba.xml` is stale (2022 items). New feed `feeds.as.com/mrss-s/pages/as/site/as.com/section/baloncesto/subsection/nba/` is fresh but **robots.txt of feeds.as.com disallows us**, and current article pages return **403** to our UA. |
| CBS Sports | HTTP 406 after the first article request (anti-bot). Feed mixes betting promos. |
| NBA.com | 403. |
| HoopsHype | 402. |
| USA TODAY | 402 on the section page and on both RSS candidates. Part of its content arrives via Yahoo syndication. |
| Sporting News | robots.txt header: use of automated systems to gather or extract data is prohibited by its Terms of Service; robots rules also disallow `/us/nba` and `/us/rss/nba`. |
| Fox Sports | **Deferred** (2026-12-07). `/nba/rss` is empty; section page has only ~3 article links (betting). The advertised feed is an `api.foxsports.com` URL with a `partnerKey`; needs explicit approval before use. Articles have clean JSON-LD `articleBody`. |

## Extraction lessons
- Try JSON-LD `articleBody` first (longest one on the page), then `body_selector`, then the automatic heuristic.
- Strip embedded social posts (tweet/Instagram blockquotes, `tweet-wrapper`) before building S: the CBS
  Klay Thompson article embedded a 2016 tweet ("43 PTS tonight") that the facts model attributed to the current
  game (see `benchmarks.md`, finding 7). The extractor always strips them (ADR 006).
- Prefer child combinators (`>`) in selectors when a site nests promo modules inside the article container.
