# Dashboard Phase A — Implementation summary

_Implemented: 2026-12-16_

## What was added

### Backend (src/serve.rs)

#### New endpoints

1. **`GET /api/drafts/<area>?status=<filter>`**
   - Lists all drafts for an area with full content
   - Optional `status` filter: `verified`, `needs_review`, `pending`
   - Returns: story_id, writer_id, title, verification status, event_date, word count, sources (name + URL), body (Markdown), verification report, and fact sheet (facts with IDs, kinds, text, and evidence)

2. **`POST /api/drafts/<story_id>/<writer_id>/approve`**
   - Copies a `verified` draft to `ready/` folder
   - Requires `X-Newsroom-Token` header for CSRF protection
   - Returns JSON with `ok: true/false` and message

3. **`GET /api/runs`**
   - Parses `journalctl --user -u newsroom.service` to extract recent pipeline runs
   - Returns: date, area, ready count, needs_review count, pending count
   - Last 200 log lines are parsed

#### Helper functions

- `parse_front_matter(text)`: extracts YAML front matter into a HashMap
- `parse_sources(fm_value)`: parses the `sources:` list from front matter
- `parse_fact_sheet(sheet_json)`: extracts facts from the JSON fact sheet
- `extract_date_from_log(line)`: extracts date from journalctl output

### Frontend (src/web/index.html)

#### New sections

1. **Approval queue** (after areas, before log)
   - **Tabs** with counts: Verified, Needs review, Pending
   - **Date filter** dropdown (populated from event dates in drafts)
   - Each draft rendered as a card with:
     - Title, writer, event date, word count, attempts
     - Verification badge (green for `verified`, yellow for `needs_review`, gray for `pending`)
     - Sources as clickable links
     - Body rendered from Markdown to HTML (basic: headers, bold, italic, links, lists, tables)
     - Collapsible fact sheet with fact IDs, kinds, text, and evidence
     - Collapsible verification report
     - **"✓ Approve" button** (only for `verified` drafts) with clear feedback:
       - Button shows "Approving…" while processing
       - On success: toast notification "✓ Approved: [title] moved to output/nba/[date]/ready/"
       - Card animates out (fade + slide) and is removed from the list
       - Tabs update counts automatically
       - On error: toast with error message, button re-enables

2. **Run history**
   - Table with recent pipeline runs
   - Columns: Date, Area, Ready, Needs review, Pending
   - Parsed from systemd journal

#### JavaScript functions

- `renderMarkdown(text)`: basic Markdown to HTML converter (headers, bold, italic, links, lists, tables, paragraphs)
- `showToast(message, type, duration)`: animated toast notifications (success/error/info)
- `loadDrafts(area)`: fetches all drafts and updates tabs/filters/render
- `updateTabs()`: updates tab counts from loaded drafts
- `updateDateFilter()`: populates date dropdown from draft event dates
- `renderFilteredDrafts(area)`: renders drafts filtered by current tab and date
- `renderDraftCard(d, area)`: renders a single draft card
- `approveDraft(d, cardEl, area)`: handles approval with animation and feedback
- `loadRuns()`: fetches and renders the run history table
- Updated `refresh()` to call `loadDrafts()` and `loadRuns()` on each poll

#### CSS additions

- `.tabs`, `.tab`: tab navigation with active state and count badges
- `.filters`: date filter dropdown styling
- `.draft-card`: card container with left border colored by verification status
- `.draft-card.approved-anim`: fade-out animation when approved
- `.draft-header`, `.draft-title`, `.draft-meta`: header layout
- `.badge`: colored badges for verification status
- `.draft-body`: scrollable container for draft content with improved Markdown styling
- `.draft-sources`: source links styled as buttons
- `.collapsible`: details/summary for fact sheet and report
- `.fact-list`: fact sheet list with ID badges
- `.draft-actions`: action buttons container
- `button.approve`: green approve button with hover state
- `table.runs`: run history table styling
- `.toast`: animated toast notifications (slide in/out)
- `.empty-state`: centered message when no drafts match filters

## How to use

1. Start the dashboard: `cargo run --release -- serve --port 8787`
2. Open `http://127.0.0.1:8787` in a browser
3. Navigate to the "Approval queue" section
4. **Switch tabs** to filter by verification status (Verified/Needs review/Pending)
5. **Filter by date** using the dropdown
6. Review each draft:
   - Read the body (rendered from Markdown)
   - Check the fact sheet (expand to see all facts with evidence)
   - Check the verification report (expand to see sentence-by-sentence verdicts)
   - Click source links to read the original articles
7. Click **"✓ Approve"** to move a verified draft to `ready/`:
   - You'll see a green toast: "✓ Approved: [title] moved to output/nba/[date]/ready/"
   - The card fades out and disappears
   - Tab counts update automatically

## Testing

- All 142 existing tests pass
- No new tests added (the endpoints are integration-level and would require mocking the DB and filesystem; the existing `serve.rs` tests cover the request parsing and authorization)

## Known limitations

1. **Area selection**: the approval queue only shows drafts for the first active area. To see other areas, you'd need a dropdown selector (not implemented).
2. **Markdown rendering**: basic only (no code blocks, blockquotes, or complex tables). Good enough for the drafts we generate.
3. **Run history parsing**: relies on specific log message formats from `pipeline.rs`. If the log format changes, the parser needs updating.
4. **No rejection/rewrite from UI**: only "Approve" is implemented. To reject or rewrite, use the CLI: `cargo run -- verify --area nba --story <ID>`.
5. **No live updates**: the approval queue is refreshed every 10 seconds (with the rest of the dashboard). No WebSocket or Server-Sent Events.

## Next steps (Phase B and beyond)

See `docs/notes/dashboard-improvements.md` for the full roadmap:
- Phase B: multimedia extraction (images, YouTube, tweets)
- Phase C: live pipeline progress
- Phase D: kanban view by story
