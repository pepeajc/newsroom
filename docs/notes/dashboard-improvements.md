# Dashboard (HTML panel) improvements

_Last updated: 2026-12-16 · translated to English 2026-12-18_

> Status: phases A–D below are **implemented** (2026-12-16); see `dashboard-phase-a.md` … `dashboard-phase-d.md`,
> and ADR 027 for manual approval. This note keeps the original analysis and plan.

## Analysis of the current state

### What the dashboard shows today

The panel (`src/web/index.html` served by `src/serve.rs`) has three blocks:

1. **Summary** — systemd timer state, schedule, next run, last run, KB backup, LLM backend.
2. **Controls** — buttons to install/enable/disable the timer, run now, stop.
3. **Per area** — the 7 pipeline stages with the models each one uses; article counts per state (`new`,
   `evaluated`, `approved`, `written`, …); draft counts per verification state; and a list of days with their
   `ready` files (title and file name only).

### What it does NOT show

| Gap | Impact |
|---|---|
| Live progress of a running pipeline | No way to know which stage it is in or how long it has been running |
| Draft content | Cannot approve/reject from the panel; the `.md` files must be opened by hand |
| Verification reports | No visibility into what failed or why |
| Fact sheets | The facts used to write are not visible |
| Original source URLs | Only in the `.md` front matter |
| Multimedia (images, videos, posts) | The extractor discards everything that is not text |
| History of previous runs | Only the last 40 log lines |

---

## Proposed improvements

### Priority 1 — Visible workflow and approval

#### 1A. Running pipeline view

**What:** while a run is active, show a temporary panel with:
- Current stage highlighted (completed in green, current with a spinner, pending in grey).
- Items processed/pending per stage (e.g. "fetch: 42/59", "evaluate: 12/42").
- Elapsed and estimated time.
- Live mini-log with the last 10 lines of the current stage.

**How:**
- `/api/status` already returns the service state; extend it with `pipeline_progress` when the service is `active`.
- `pipeline.rs` already tracks `StageResult`; expose progress through a temporary file
  `data/pipeline-progress.json` that `serve` reads.
- The page polls every 5 s during a run.

**Effort:** medium. Needs incremental progress writes from `pipeline.rs`.

#### 1B. Draft approval panel

**What:** a section with the drafts to review (`needs_review` and unpublished `verified`), shown as cards with:
- Title, writer, verification state (green/yellow badge).
- The draft content rendered (Markdown → HTML).
- The fact sheet as a list of facts with their evidence.
- Original source URLs (clickable).
- The verification report (collapsible).
- Buttons: **Approve** (moves to `ready/`), **Reject**, **Rewrite** (runs `verify --story` again).

**How:**
- New endpoint: `GET /api/drafts?area=<id>&status=verified|needs_review|pending`.
- New endpoint: `POST /api/drafts/<id>/approve` (copies to `ready/`).
- `serve` reads the `.md` files under `output/<area>/` and the `.report.md` reports.
- Render Markdown in the client (small embedded renderer, no CDN because of the CSP).

**Effort:** high. The largest piece, but the one with the most value for the user.

#### 1C. Run history

**What:** a table with the last N runs (date, duration, articles/drafts/ready per area, errors).

**How:** parse `journalctl --user -u newsroom.service`, or write `data/runs.jsonl` at the end of every `run`.

---

### Priority 2 — Multimedia in drafts

Needs changes in the extractor and in how drafts are stored and shown.

#### 2A. Multimedia extraction during the body fetch

**What:** when `fetch_body()` downloads an article, extract besides the text:
- **Images:** `<img>` URLs with `alt` text, `og:image`, `twitter:image`. Not downloaded.
- **YouTube videos:** `youtube.com/embed/...` iframes or `youtube.com/watch?v=...` links.
- **X/Twitter posts:** `blockquote.twitter-tweet` or `x.com/*/status/*` links (with `data-tweet-id` for embeds).
- **Other embeds:** Instagram, TikTok (already discarded; consider at least keeping the URL).

**How:**
- New struct `MediaItem { kind, url, caption, thumbnail_url? }` in `fetcher/extract.rs`.
- `Extracted` gets `pub media: Vec<MediaItem>`.
- Relevant images are those NOT inside the `STRIP` elements (avoid ads, nav, etc.).
- YouTube videos are detected by URL pattern in `<a href>` and iframes.
- Tweets are detected by `blockquote.twitter-tweet` (currently discarded: change to "keep the URL, drop the
  content").

#### 2B. Storing multimedia in the DB

**What:** new table `article_media`:
```sql
CREATE TABLE article_media (
  id INTEGER PRIMARY KEY,
  article_id INTEGER REFERENCES articles(id),
  kind TEXT NOT NULL,         -- 'image', 'youtube', 'tweet', 'other'
  url TEXT NOT NULL,
  caption TEXT,
  thumbnail_url TEXT,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
);
```

Simpler alternative (the one implemented): store it as JSON in a `media` column of `articles`.

#### 2C. Multimedia in the draft front matter

**What:** the writer adds to the front matter:
```yaml
media:
  - kind: image
    url: "https://..."
    caption: "Tatum celebrates the NBA Cup win"
  - kind: youtube
    url: "https://www.youtube.com/watch?v=..."
  - kind: tweet
    url: "https://x.com/ESPNNBA/status/..."
```

**How:** the fact sheet already reaches the writer; pass `media` too. Either the writer prompt includes the URLs in
the front matter or, better, `writer.rs` injects the media front matter deterministically after the LLM call.

#### 2D. Rendering multimedia in the dashboard

**What:** in the approval panel (1B), each draft shows:
- Images as `<img>` with lazy loading.
- YouTube as an iframe embed.
- Tweets as an embedded blockquote (or a screenshot through the X API, but that is external).
- A link to the original source, always visible.

---

### Priority 3 — Open view of the work in progress

#### 3A. Story view (not only articles)

**What:** the dashboard groups by story, not by individual article:
- Each story shows: reference title, its articles (source + title + URL), current stage, editor evaluation, fact
  sheet, drafts, verification.
- Clicking a story expands it to show its whole path.

**How:**
- The DB already has `stories` + `articles` (FK) + `evaluations` + `fact_sheets` + `drafts`.
- New endpoint: `GET /api/stories?area=<id>&stage=all|pending|approved|written|verified`.
- Kanban or timeline view in the HTML.

#### 3B. Visual pipeline timeline

**What:** an interactive flow diagram where each story moves from stage to stage, shown as columns (kanban) or as
connected nodes.

---

## Suggested implementation (phases)

### Phase A — Quick value (1–2 days)

1. `/api/drafts` endpoint listing drafts with their content.
2. "Approval queue" section rendering drafts as cards with: title, writer, verification badge; draft body
   (basic Markdown → HTML); source URLs (from the front matter); collapsible verification report; fact sheet as a
   list.
3. "Approve" button that moves the draft to `ready/`.

No extractor or DB changes: it only serves the files already in `output/`.

### Phase B — Multimedia (2–3 days)

1. Change `fetcher/extract.rs` to extract images, videos and tweets.
2. New `media` column in `articles` (JSON) or an `article_media` table.
3. Pass `media` to the writer for the front matter (or inject it deterministically).
4. Render multimedia in the approval panel.

### Phase C — Live pipeline (1 day)

1. `pipeline.rs` writes `data/pipeline-progress.json` at every stage.
2. The dashboard shows it as a per-stage progress bar.

### Phase D — Story view (2–3 days)

1. `/api/stories` endpoint with the full data of each story.
2. Kanban or timeline view in the HTML.

---

## Technical considerations

### CSP (Content Security Policy)

The current CSP is `default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'`.
Rendering external images, YouTube iframes or X embeds needs:
- `img-src https: data:` (images from external sources).
- `frame-src https://www.youtube.com https://platform.twitter.com` (embeds).
- Do NOT change `script-src` (X tweet embeds need scripts → use a static `<blockquote>` with a link, or a
  screenshot).

### Markdown rendering

No CDN (CSP). Options:
- Markdown → HTML in Rust (`serve.rs`) before sending it, adding `pulldown-cmark` as a dependency (it is not a
  transitive dependency of `scraper`).
- Or a minimal inline JS renderer (~100 lines for the cases we use: `#`, `##`, `**`, `_`, `-`, `>`, links).

### Extractor cost

Multimedia extraction must not slow the fetch down. Images and videos are found in the HTML already downloaded (no
extra requests); only URLs are stored.

### X (Twitter) posts

- The X API needs authentication → discarded.
- Alternative: keep the tweet URL and show a link the user can click.
- If the tweet has an image/video and is embedded in the article, there is sometimes a
  `<meta property="og:image">` with the thumbnail.
- A full embed would need X's oEmbed API (`publish.twitter.com/oembed?url=...`): no auth, but one extra request.

### YouTube videos

- Detect `youtube.com/embed/<ID>` iframes → extract the video id.
- In the dashboard, render as an iframe embed (needs `frame-src` in the CSP).
- Light alternative: thumbnail + link (no iframe, no CSP change).

---

## Priority summary

| # | Improvement | Value | Effort | Depends on |
|---|---|---|---|---|
| 1B | Approval panel with content | **High** | High | Nothing |
| 3A | Story view (kanban) | **High** | Medium | Nothing |
| 1A | Running pipeline with progress | Medium | Medium | `pipeline.rs` |
| 2A–D | Multimedia (images, videos, tweets) | **High** | High | Extractor + DB + writer |
| 1C | Run history | Medium | Low | journalctl or `runs.jsonl` |

**Recommendation:** start with 1B (approval panel) + 1C (history), which give immediate value without touching the
pipeline. Then multimedia (2A–D) and the live pipeline (1A).
