# NBA sources — findings (input for Phase 2)

Checked 2026-12-06 with UA `LocalNewsroom/0.1 (internal use)`. Python `urllib.robotparser` says our UA may fetch
article and RSS paths on all of these; their `Disallow: /` lines target specific (mostly AI) crawlers.
Re-check before going live.

| Source | Lang | Feed | Notes |
|---|---|---|---|
| CBS Sports | en | `https://www.cbssports.com/rss/headlines/nba/` (36 items) | **Returns HTTP 406 after the first article request** (anti-bot). Not usable without fighting it → drop. Feed mixes betting promos (prefilter `exclude_words` catches "odds", "betting"). |
| Yahoo Sports | en | `https://sports.yahoo.com/nba/rss/` | Works. Some articles are USA TODAY syndication. HTML has a sneaker photo-gallery caption block inside the body — needs a tight `body_selector` or a cleanup rule. |
| ESPN | es (geo) | `https://www.espn.com/espn/rss/nba/news` | From Spain the feed returns ESPN Deportes (Spanish) items under `/basquetbol/nota/`. |
| Mundo Deportivo | es | `https://www.mundodeportivo.com/rss/baloncesto/nba.xml` (100 items) | Works. JSON-LD `articleBody` contains the clean full text — prefer it over `<p>` scraping. EFE-style game recaps with full box-score numbers. |
| AS | es | `https://as.com/rss/baloncesto/nba.xml` (60 items) | Feed OK; articles not tested yet. |
| Marca | es | `https://e00-marca.uecdn.es/rss/baloncesto/nba.xml` (50 items) | Feed OK; articles not tested yet. |
| NBA.com | en | `https://www.nba.com/news/rss.xml` | 403. |
| HoopsHype | en | `https://hoopshype.com/feed/` | 402. |

Extraction lesson: try JSON-LD `articleBody` first, then the configured `body_selector`.
Strip embedded social posts (tweet/Instagram blockquotes, `twitter-tweet` embeds) before building S: the CBS
Klay Thompson article embedded a 2016 tweet ("43 PTS tonight") that the facts model attributed to the current
game (see `benchmarks.md`, finding 7).
