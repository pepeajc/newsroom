# Dashboard Phase D — Kanban View

_Implemented: 2026-12-16_

## Summary

Added a kanban view to visualize the complete workflow of all stories from initial fetch to final publication. Each story is displayed as a card in one of 6 columns representing its current stage in the pipeline.

## What was added

### Backend (src/db.rs)

#### New types

- `KanbanStory` — Complete story information for kanban display:
  - `story_id`, `ref_title`, `created_at`, `article_count`
  - `evaluation: Option<KanbanEvaluation>` — editor's evaluation if present
  - `fact_sheet: bool` — whether fact sheet exists
  - `drafts: Vec<KanbanDraft>` — all drafts for this story
  - `current_stage: String` — current pipeline stage

- `KanbanEvaluation` — Editor's evaluation:
  - `article_id`, `score`, `category`, `rumour`, `reason`
  - `approved: bool` — whether the evaluation was approved

- `KanbanDraft` — Draft information:
  - `writer_id`, `verification`, `attempts`

#### New methods

- `Db::kanban_stories(area) -> Result<Vec<KanbanStory>>`
  - Returns up to 50 most recent stories for an area
  - Determines current stage based on what exists:
    - `written` if drafts exist
    - `fact_sheet` if fact sheet exists
    - `approved` if evaluation is approved
    - `evaluated` if evaluation exists but not approved
    - `fetched` if articles exist
    - `new` otherwise

- `Db::get_kanban_evaluation(story_id) -> Result<Option<KanbanEvaluation>>`
  - Gets the evaluation for a story (if any)

- `Db::get_kanban_drafts(story_id) -> Result<Vec<KanbanDraft>>`
  - Gets all drafts for a story

### Backend (src/serve.rs)

#### New endpoint

`GET /api/kanban/<area>` — Returns all stories with complete workflow information for kanban display

### Frontend (src/web/index.html)

#### New CSS

- `.kanban-container` — Flex container for columns with horizontal scroll
- `.kanban-column` — Column styling with border and padding
- `.kanban-column-title` — Column header with count badge
- `.kanban-card` — Story card with hover effects
- `.kanban-card-badge` — Stage badges with color coding:
  - `new` (gray)
  - `fetched` (dark gray)
  - `evaluated` (orange)
  - `approved` (green)
  - `fact_sheet` (cyan)
  - `written` (blue)

#### New UI elements

- **Kanban toggle button** in Controls section to switch between kanban and approval views
- **Kanban section** with 6 columns:
  1. New — Stories just created
  2. Fetched — Articles downloaded and grouped
  3. Evaluated — Editor has scored/routed
  4. Approved — Editor approved for processing
  5. Fact Sheet — Facts extracted and verified
  6. Written — Drafts generated

- **Story cards** showing:
  - Reference title
  - Article count
  - Current stage badge (color-coded)
  - Evaluation score (if evaluated)
  - Draft count (if drafts exist)

#### New JavaScript functions

- `loadKanban()` — Fetches stories from `/api/kanban`
- `renderKanban(stories)` — Renders the kanban board with 6 columns
- `createKanbanCard(story)` — Creates a card element for a story

## How it works

1. User clicks "Kanban View" button in Controls
2. Approval queue, run history, and log sections are hidden
3. Kanban section is shown with 6 columns
4. Frontend calls `/api/kanban/<area>` to get all stories
5. Stories are grouped by `current_stage` into appropriate columns
6. Each story is rendered as a card with:
   - Title
   - Article count
   - Stage badge (color-coded)
   - Evaluation score (if present)
   - Draft count (if present)
7. User can click "Approval View" to switch back

## Testing

- All 149 existing tests pass
- Manual testing: start dashboard, click "Kanban View", verify stories appear in correct columns
- Verified with real data from NBA area

## Known limitations

1. **Limited to 50 stories** — Only the 50 most recent stories are shown (ordered by created_at DESC)
2. **No drag-and-drop** — Cards cannot be moved between columns manually
3. **Read-only view** — Cards are clickable but don't open details yet
4. **No filtering** — Cannot filter by date, category, or other criteria
5. **Single area** — Only shows stories for the first active area (usually "nba")

## Future improvements

- Add filtering by date range, category, or verification status
- Add click-to-expand for story details (articles, evaluation, fact sheet, drafts)
- Add drag-and-drop to manually move stories between stages
- Add search functionality
- Add ability to switch between areas
- Add metrics/counters for each stage
- Add "stale story" detection (stories stuck in a stage for too long)
