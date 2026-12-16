# Dashboard Phase C — Live Pipeline Progress

_Implemented: 2026-12-16_

## Summary

Added real-time visibility into the pipeline execution. When `cargo run -- run` or the systemd timer triggers a pipeline run, the dashboard now shows a progress panel at the top with all stages and their current status.

## What was added

### Backend (src/progress.rs + src/main.rs)

#### New module: progress.rs

- `PipelineProgress` struct: tracks running state, current area/stage, status, elapsed time, completed stages
- `StageStatus` enum: `Running`, `Pending`, `Completed`, `Failed`, `Skipped`
- Writes incremental JSON to `data/pipeline-progress.json`
- Uses `AtomicBool` for thread-safe running state tracking
- Functions: `start()`, `update_stage()`, `finish()`, `read_progress()`

#### Integration in main.rs

Modified `run_pipeline()` to call progress tracking at each stage:
1. `progress::start(area)` before the pipeline begins
2. `progress::update_stage(area, stage, status)` before and after each stage
3. `progress::finish()` when the pipeline completes

Stages tracked:
- fetch
- evaluate
- facts
- write
- verify
- publish
- rosters (optional, weekly)

### Backend (src/serve.rs)

#### New endpoint

`GET /api/progress` — Returns the current `PipelineProgress` JSON or `{ "running": false }` if no progress file exists.

### Frontend (src/web/index.html)

#### New UI elements

1. **Progress panel** (top of dashboard, below header)
   - Auto-shows when pipeline is running, auto-hides when finished
   - "Hide/Show" toggle button
   - Header with area name and start time
   - Stage badges showing status with icons and colors:
     - ○ Pending (gray)
     - ◌ Running (blue, pulsing animation)
     - ✓ Completed (green)
     - ✗ Failed (red)
     - ⊘ Skipped (gray, dimmed)
   - Mini-log showing last 20 lines from the main log

2. **Polling**
   - `updateProgress()` called every 10s in the `refresh()` loop
   - Fetches `/api/progress` and updates the UI

3. **CSS**
   - `#progress-panel` container with transitions
   - `.stage-badge` with status-specific colors and animations
   - `@keyframes pulse` for the running stage
   - `.progress-log` with monospace font and scroll

## How it works

1. User triggers a pipeline run (manually or via timer)
2. `main.rs` calls `progress::start()` → writes initial JSON with `running: true`
3. Before each stage: `progress::update_stage(area, stage, Running)`
4. After each stage: `progress::update_stage(area, stage, Completed/Failed/Skipped)`
5. Dashboard polls `/api/progress` every 10s
6. If `running: true`, the progress panel appears with live updates
7. When pipeline finishes: `progress::finish()` → sets `running: false`
8. Next poll hides the panel

## Testing

- All 143 tests pass (142 existing + 1 new test for progress serialization)
- No integration tests for the live tracking (would require running a full pipeline)
- Manual testing: start `cargo run -- serve`, trigger a run in another terminal, observe the dashboard

## Known limitations

1. **Polling interval**: 10s means you might see a stage complete just before the UI updates. Could be reduced to 2-3s but increases server load.
2. **Single file**: only tracks one pipeline at a time. If multiple areas run concurrently, the progress file gets overwritten.
3. **No ETA**: doesn't estimate time remaining. Would need historical data or per-stage timing.
4. **No stage details**: doesn't show counts (e.g., "42/59 articles fetched"). Would need to extend the progress struct.
5. **Log duplication**: the mini-log duplicates the main log section. Could be deduplicated or removed.

## Future improvements

- Add per-stage timing and ETA estimation
- Show item counts (e.g., "12/42 evaluated")
- Add a "Cancel" button to stop the pipeline
- WebSocket or Server-Sent Events for instant updates instead of polling
- Track which stories are being processed in each stage
