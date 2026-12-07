# 006 — Fetcher design: own body extraction, jiff, robots policy

- **Date:** 2026-12-07
- **Status:** accepted

## Context
Phase 2 needs listings (RSS/HTML) and article bodies from real NBA sites. PLAN §7 listed `chrono` and
"a readability-style crate (evaluated in Phase 2)". Real-site probing (`docs/notes/sources-nba.md`) showed that
Spanish sources ship clean JSON-LD `articleBody`, English ones need a CSS selector, and embedded tweets must go.

## Decision
- **Body extraction is our own code** (`src/fetcher/extract.rs`): JSON-LD `articleBody` (longest) →
  `body_selector` → heuristic (parent whose direct `<p>` children hold the most text). Always strips
  scripts, captions, nav/header/footer/aside and social embeds. < 300 chars ⇒ "not found". No readability crate:
  ~150 lines, deterministic, testable with fixtures, and selectors already cover our sources.
- **`jiff` instead of `chrono`**: `feed-rs` 3 exposes `jiff` dates; one date library only.
- **robots.txt** (`texting_robots`), fetched once per origin: 4xx ⇒ allow all; 5xx/network error ⇒ don't crawl.
- **Rate limit per host** (`delay_between_requests_ms`), robots.txt requests included; hosts run in parallel.
- `reqwest` with default rustls TLS. `fetch` only supports `--dry-run` until persistence (Phase 3).

## Consequences
- New sites may need a `body_selector`; check with `fetch --dry-run --bodies N --full-body`.
- JSON-LD bodies (Marca, Mundo Deportivo) come as one paragraph (no line breaks in `articleBody`).
