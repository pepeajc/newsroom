# Tennis sources — findings (work in progress)

Survey started 2026-12-15 (Phase 9). Config: `config/areas/tennis/sources.toml`. **All candidates are
`active = false`** until robots.txt/terms and extraction are reviewed. RSS endpoints returned HTTP 200 on
2026-12-15 with UA `LocalNewsroom/0.1 (internal use)`; that is only a reachability check, not a robots/terms review.

## Candidates (inactive)

| Source | Lang | Feed | Status |
|---|---|---|---|
| Mundo Deportivo Tenis | es | `https://www.mundodeportivo.com/rss/tenis.xml` | reachable; robots/terms and body extraction pending |
| Marca Tenis | es | `https://www.marca.com/rss/tenis.xml` | reachable; robots/terms and body extraction pending |
| ESPN Tennis | en | `https://www.espn.com/espn/rss/tennis/news` | reachable; robots/terms and body extraction pending (ESPN's NBA feed flips languages; check the same here) |
| BBC Sport Tennis | en | `https://feeds.bbci.co.uk/sport/tennis/rss.xml` | reachable; robots/terms and body extraction pending |

## Rejected / unavailable

| Source | Why |
|---|---|
| ATP Tour official RSS (`atptour.com/en/media/rss-feed/xml-feed`) | HTTP 403 to our UA on 2026-12-15 |
| WTA official RSS (`wtatennis.com/rss`) | HTTP 404 on 2026-12-15 |

## Activation checklist (before setting `active = true`)

1. Read robots.txt and site terms for each host; record the result here. Drop a source that forbids us.
2. Set one source `active = true` temporarily and run `cargo run -- fetch --area tennis --dry-run --bodies 3 --full-body`.
3. Review body extraction (`JSON-LD articleBody` → `body_selector` → automatic) and add a selector if needed.
4. Check feed noise and `url_contains` filters (site-wide feeds need filtering by `/tennis/` or similar).
5. Only then set `active = true` on the sources that pass, flip the area `active = true`, and run
   `cargo run -- run --area tennis --dry-run` before the first real run.
