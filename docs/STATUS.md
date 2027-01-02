# Status

_Last updated: 2027-01-02_

## Current phase
**Phases 0–8: DONE** (the per-phase log moved to `docs/notes/history.md`). Phase 8's two optional items are
implemented in worktrees (semantic dedup `semantic-dedup`, box scores `box-scores`), pending merge/deploy after
observing the morning runs; the post-8 cloud backend (ADR 020) exists as an opt-in.
The first live `run` was on 2026-12-12. The systemd timer is **installed and enabled** (2026-12-13, `Persistent=true`):
two runs on 2026-12-14 (10:17 and 12:23, each 10 ready + 4 `needs_review`); the 2026-12-15 17:19 catch-up on resume
found no DNS and stored 0 articles.

## Done (recent)
- Final scores checked in code (2027-01-02, ADR 038): winner's points first, and a result between two teams must match the stored box score (`src/scores.rs`, in `facts` and `verify`). Watch `score order fixed` / `result dropped` in the run log.
- Short clean drafts no longer held (2027-01-02, ADR 024 amendment): `min_publish_words` (recap 100, market 95) apart from the writing target; `analyst`/`explainer` unchanged. The dashboard says why each draft is held. Open: two sheet errors the verifier accepted (1067 "partido 127", 1071 headline; `docs/notes/verification-incidents.md`).
- Team totals no longer lost (2027-01-01, ADR 031 amendment): each team's box-score line is split in two, under the evidence limit. Applies to games fetched from now on.
- Repeated events caught before approval (2027-01-01, ADR 037): `[general] same_event_check`; the editor model finds and confirms the pair (10 of 89 approved stories were repeats). Watch `DUPLICATE` lines in the run log for false ones.
- Main news exported without an embed (2027-01-01, ADR 028 amendment): `[export] embeds_optional_from = { noticia = 9 }`. To confirm with the app team: noticias may now arrive with `embeds: []`.
- Source team wins over an outdated KB card (2027-01-01, ADR 014 amendment, incident 739): cards older than a trade were overwriting correct box-score teams. 16 cards updated the same day (`kb/_proposals/nba/done/card-updates-2027-01-01.patch`). Still open in `rosters-2027-01-01.md`: McCullar Jr. and Beekman (no exit date), 4 players without a card. Watch `KB outdated` in the run log.
- Videos must play in Spain (2026-12-30, ADR 033 amendment): 14 of 45 linked videos were blocked there (NBA channel full-game highlights, `embeddable` but limited to 24 countries). `[youtube] region = "ES"`; `videos` checks `regionRestriction` every run, unlinks blocked videos and looks for another; blocked article embeds stay out of digest and export. Crónicas now take team-channel videos (the channel counts as its team, only after tip-off, "highlights" win ties): 7/8 on a copy of the DB. To observe: the 31 December morning run. Restart `serve` after this change.
- Wait and retry at boot (2026-12-30, ADR 035): the timers fired at boot before DNS/Ollama were up and lost the mornings of 28-30 December; `run` and `deliver` now wait up to 5 min and systemd retries failures every 10 min (4 starts in 3 h). To observe: the next cold boot.
- Scoreboard games always pass (2026-12-30, ADR 036): `[general.always_pass]`; on 29 December the editor scored every box score and preview 4 and none was written. The score now only ranks them inside the quotas.
- Previews up to 72 h ahead (2026-12-24, ADR 030 amendment): scoreboard window 48 → 72 h (4 ESPN days, `max_items = 45`), records dated ("updated to <day>"), event date accepted up to 84 h ahead, Previas digest at 10:30 instead of 17:00.
- Previews in Spanish time (2026-12-24, ADR 030 amendment): `reader_time` on the `schedule` source makes the item state the start only in Europe/Madrid, computed in code; facts, writer and verifier never convert. To observe: how the writer words games after midnight.
- Chronicles first (2026-12-24, ADR 034): `[general] first_pass = "results"` makes `run` finish the box-score chronicles up to publish, then fetch again and do the rest; timers run 06:30 + 15:00, deliver 09:00 / 10:30 / 11:30 / 17:00. `preview` minimum 70 words (4/4 previews were held back by length alone); a story no writer can use no longer takes a slot. To observe in the 25-dic run: chronicles ready before 09:00. Editor scoring box scores 4 instead of 8: solved by ADR 036.
- Noticias need an embed; YouTube videos from official channels (2026-12-23, ADR 033 + ADR 028/019 amendments): new stage `videos` (and `newsroom videos --area nba`) reads the uploads of the NBA + 30 team channels with the Data API (`YOUTUBE_API_KEY` in `env.local`; RSS is disallowed by robots.txt), links a video when it shares both teams or a person plus one more entity with the story (KB tagger), checks it is embeddable, and spends up to 15 searches a run on noticias with no embed. The export takes media from the whole story (draft first, then other articles, then videos) and `[export] embeds_min = { noticia = 1 }` leaves out a noticia with no post on X or video (`skipped` list with reasons). First day: crónicas with video 0/4 → 4/4; noticias kept 1/4 (the other 3 name nobody the KB knows).
- One digest per content type (2026-12-23, ADR 028 + 019 amendments): `[[delivery.digests]]` Crónicas / Noticias / Previas (`not_before = "16:30"`), each its own email with its own JSON attachment; `deliver --digest <id>`; dashboard row per digest. Timers: run 07:00 + 15:00, deliver 09:00 / 11:30 / 17:00; the dashboard shows every `OnCalendar`. Next: phase 3 (noticias need image + X/YouTube).
- Previews unblocked (2026-12-23, ADR 030 amendment): scoreboard previews get their own story (like box scores) and a per-category threshold `category_threshold = { previews = 5 }` (they scored 4–6 under 7; one preview in five days). Release binary rebuilt; to observe in the 24-dic morning run. Phases 2 and 3 follow below/above.
- Dashboard warns when the release binary is older than the code (2026-12-23, ADR 021 amendment): "Release binary" card + status-bar item.
- B false alarms (2026-12-23, ADR 018 amendment): each flagged sentence (not the title) gets a second look on its own and the flag stands only if confirmed; prompt says a sentence may join facts. Batteries: 10/10 + 1/1 + new `verifier_multifact.toml` 2/2, no false alarms.
- Short drafts (2026-12-23, ADR 016 amendment): `write` retries once a draft below its `word_range` when the sheet has ≥ 10 facts (6 of the 9 short drafts so far), keeping the retry only if longer and within range. To observe in the next runs: `[short]` lines in the run log.
- ADR 032 amendment (2026-12-23): a box score gets its own story because its source is `kind = "results"`, not by matching "Box Score"/"Final:" in `src/`.
- Cronica image-optional fix (2026-12-23): JSON export dropped chronicles without a cover image; added `"cronica"` to `image_optional` alongside `"pronostico"` in `config/areas/nba/area.toml`. Re-exported 2026-12-23 digest: 4 noticias + 4 crónicas now included.
- Feed v2 phase 3 (2026-12-23, ADR 028 amendment): source media details stored per article (image size/caption/credit as the page states them, the paragraph around each post or video, YouTube title/channel via oEmbed; posts deduplicated by canonical URL); embeds get a config `title` (`[export] embed_titles`), `author` (@handle / channel), `published_at` (post id), a literal body-sentence `anchor` and are ordered by it; images get credit/caption/width/height/anchor; `featured_player` = better ESPN leader (same measure) of a scheduled game. X oEmbed not used (robots.txt), so post `text` is null. Applies to bodies downloaded from now on.
- Box scores always create their own story (2026-12-23, ADR 032): morning run lost the 3 game chronicles because the box scores joined existing preview stories (same teams, evaluated as `previews` days earlier); `db::store_item` now skips the story-matching logic for articles with `source` containing "Box Scores" or title starting with "Final:", and a regression test (`box_scores_do_not_join_preview_stories`) prevents it. 185 tests green.
- Feed v2 phase 2 (2026-12-23, ADR 028 amendment): ESPN game data stored per article (`articles.game_json`, backfilled when the source lists it again), export `game` (crónica/pronóstico), `teams` (game teams home first; else title teams + `plays_for` of title players, from KB `official_name`/`abbr`), pronóstico slug from area `[export] slugs` + `month_names`, `featured_player: null`, `schema_version: 2`. KB team cards: optional `abbr` (unique) and `official_name`; local NBA cards got tricodes + "LA Clippers". Real crónicas/pronósticos get `game` from the next morning run (existing articles have no `game_json` until re-listed).
- Feed v2 phase 1 for the consumer app (2026-12-22, ADR 028 amendment; spec from the app team): export items carry `piece_type`/`subtype` from area `[export]` rules (chronicle only with a box score, pronóstico only with a scoreboard item, per-rule rumour subtype), `media` = images with `role`, deduplicated `embeds` with `id`/`kind`, pronósticos may ship without an image; writer `requires_source` (preview needs `schedule`). `schema_version` stays 1. Next: phase 2 (`game`, `teams` with abbr, pronóstico slug → v2), then phase 3 (embed text/anchor, image metadata, `featured_player`).
- Idea parked (2026-12-22): correction notices for delivered digests, tied to what was sent — `docs/notes/corrections-design.md`. Decision for now: no correction emails; the app learns from the error. First missing piece: `deliveries` stores only a count, not which drafts were sent.
- B sentence split (2026-12-22, ADR 018 amendment): table rows judged with their column labels, "P.J." no longer splits. Audit then found a real error in 628 (facts model: "Sixers beat the Bulls", it was Dallas); Both 628 drafts rejected; the explainer had gone out in the 2026-12-21 digest. `facts::drop_foreign_results` (ADR 014) now drops a result between teams that are not the story's players' teams.
- Facts-stage team check (2026-12-21, ADR 014 amendment): `reconcile_teams` fixes or drops a fact whose `team` contradicts the KB `plays_for` of its subject (found by the audit, story 514).
- Game chronicles + Klay Thompson incident (2026-12-20, ADR 031, `docs/notes/verification-incidents.md`): a new source
  `ESPN Box Scores` (`kind = "results"`) turns every game finished in the last 36 h into a box-score item (`Final: …`),
  routed to `recap`, quota `games = 8` on top of 5 + 5 previews; 07:30 sees the night's games. Verification gets a
  deterministic team check (`Check::Team`: "Por los Clippers, <Miami player>", against the sheet and against the KB `plays_for`), facts drop "shooting splits", writer
  rules 10–11, a verifier team test and trap `por_team_swap` (10 traps + 2 clean). `/verification-incident` is the
  procedure for the next report. Editor `evaluate --labelled`: 31/32 (both new "Final:" cases pass at 8 and 9; the miss is the borderline "Five Winners, Two Losers" scored 7). A real `run` with chronicles is still to be observed.
- Dashboard UX pass + manual rejection (2026-12-18, ADR 027 amendment): review queue first (needs review → ready →
  approved → rejected → verifying), collapsed cards, approve only for `needs_review`, `rejected` state with
  restore, edition strip, YouTube as thumbnail link, editor no longer wiped by the 10 s refresh, Markdown escaped.
  Next from the dashboard plan: NBA previews.
- Game previews (2026-12-18, ADR 030; 5 stories + 5 previews a day via `extra_daily_quota`): category `previews` + writer `preview` (section "Previas"), RSS + ESPN scoreboard calendar (`kind = "schedule"`; NBA.com blocks bots). Editor checked with `evaluate --labelled` (outcome 30/30, previews cases added); writer/verifier not run on previews yet.
- Email attaches the JSON export (2026-12-18, ADR 028 amendment): `newsroom-<area>-<day>.json`, whole day, also saved as `export.json`.
- JSON export for another app (2026-12-18, ADR 028 amendment; also `slug`, `reading_time_min`, `embeds` shaped for the `cms-contentful-app` `blogPage`/`embedItem` model): `newsroom export` / `GET /api/export/<area>` / "Download JSON"; image mandatory (others skipped and listed), tweet/YouTube reported in `coverage`, never invented.
- Duplicate guard + late items (2026-12-18, ADR 029 and ADR 028 amendment): the daily selection skips a second
  report of the same single-subject event (the Kawhi pair 518/530; `semantic-dedup` measured 0.74 < 0.80, would not
  have merged them); the digest is idempotent per draft, late approvals go out as an update (timer also at 11:30).
  Existing duplicate 530 (or 518) of 2026-12-18 still has to be rejected by hand in the dashboard. 162 tests green.
- Daily digest email (2026-12-18, ADR 028): `newsroom deliver` + `newsroom-deliver.timer` (08:30), sections per
  writer, Resend/file transport, idempotent per day, dashboard preview/send. **Live since 2026-12-19** (`enabled = true`, Resend; first mails on the 19th and 20th). To change it set
  `[delivery]` (`enabled`, `from`, `to`) in `config/global.toml`, `RESEND_API_KEY` in `env.local` (verified sender
  domain), `cargo build --release`, then "Install timer" + "Enable" in the dashboard. 159 tests green.
- Verifier and manual-approval fixes from the morning review (2026-12-18): A accepts quotes found in the sheet headline;
  `repair_quotes` swaps a near-exact quotation for the sheet's words before each pass (ADR 017 amendment). Dashboard
  approval keeps attempts + report and marks the front matter; edits stay `needs_review`, re-run A and recompute
  `words` (also fixes a broken closing `---`); area from the DB, no hard-coded fallback; `verify --all` skips
  `approved_manual` (ADR 027 amendment).
- Review of the morning runs 2026-12-16/17/18 (2026-12-18, `docs/notes/morning-runs-review.md`): all stages ok;
  of the 6 recent `needs_review`, 3 are the length gate (recap 84/88/110 words, two with 12–18 facts → the writer,
  not the sheet), 1 a real quote error (367, «todos» dropped), and the A flag on 333 plus the B flags on 367/433 are
  false alarms (headline quote; multi-fact sentences). New known limit 4: surname alias matching inside another
  name (DeAndre vs Michael Jordan). ADR 027 records manual approval and its gaps; `dashboard-improvements.md`
  translated to English; `check.sh` green again (clippy from 7a87c4d + docs index).
- Dashboard manual approval (2026-12-17): drafts `needs_review` can now be approved or edited directly from the dashboard. New POST endpoint `/api/drafts/<story_id>/<writer_id>/approve` accepts both `verified` and `needs_review` drafts, copies them to `ready/`, and marks them as `approved_manual` in the DB. New POST endpoint `/api/drafts/<story_id>/<writer_id>/save` saves edited draft content to disk. Frontend shows a new "Approved" tab with all manually approved drafts (blue badge, banner indicating they will be published). UI refreshes automatically after approval. The publish stage (`output.rs`) now recognizes `approved_manual` as a valid publishable state alongside `verified`. Added `serde::Serialize` derive to `Published` struct to enable JSON serialization in API responses. Added "Publish now" button to manually trigger publish step and generate `INDEX.md` for approved drafts without waiting for the next run. 149 tests green.
- Dashboard Phase D (2026-12-16): kanban view showing all stories grouped by their current stage (new, fetched, evaluated, approved, fact_sheet, written). New endpoint `GET /api/kanban/<area>` returns stories with their complete information (articles count, evaluation, fact sheet presence, drafts). Frontend shows 6 columns with cards for each story, displaying article count, current stage badge, evaluation score, and draft count. Toggle button to switch between kanban and approval views. 149 tests green.
- Dashboard Phase B (2026-12-16): multimedia extraction and display. Extractor (`fetcher/extract.rs`) now captures `og:image` as main thumbnail, YouTube videos (from embeds and links), and X/Twitter posts (from links, normalized to `x.com`). New DB column `media` (JSON) in `articles` stores extracted items. Writer includes media in draft front matter. Dashboard renders images inline, YouTube as embeds, and tweets as links. CSP updated to allow `img-src https:` and `frame-src https://www.youtube.com`. 6 new tests for multimedia extraction, 149 tests green.
- Dashboard Phase C (2026-12-16): live pipeline progress shown at the top of the dashboard. New module `progress.rs` writes incremental JSON to `data/pipeline-progress.json` during each stage. Endpoint `GET /api/progress` reads it. The UI shows a panel with all stages (fetch → evaluate → facts → write → verify → publish → rosters) as badges with status icons (○ pending, ◌ running with pulse animation, ✓ completed, ✗ failed, ⊘ skipped). Auto-hides when no pipeline is running. Includes a mini-log with the last 20 lines. 143 tests green.
- Dashboard Phase A (2026-12-16): approval queue with full draft content (body, fact sheet, verification report, source URLs), "Approve" button to move verified drafts to ready/, run history table from systemd journal. New endpoints: `GET /api/drafts/<area>`, `POST /api/drafts/<story_id>/<writer_id>/approve`, `GET /api/runs`. Basic Markdown rendering in the browser. 142 tests green.
- Minor cleanup (2026-12-16): `scripts/tests/kb_backup_rotation.sh` (keep=2 and default 8) runs in `check.sh`;
  dashboard summary shows the weekly KB backup timer/service state (`sysd::Status.backup_timer/backup_service`);
  known limits reviewed and triaged in `docs/notes/known-limits.md` (no verifier/grouping changes while observing).
- Phase 9 scaffold (ADR 025): second area `tennis` (ATP/WTA) created from `_template/` — 8 categories, 3 writers
  (recap/analyst/explainer) with calibrated ranges, glossary, local `kb/tennis/{players,tournaments}` dirs; area and
  4 RSS source candidates `active = false` pending robots/terms review (`docs/notes/sources-tennis.md`).
  `config check`, `kb validate --area tennis` and `run --area tennis --dry-run` pass.
- Writer length calibration (ADR 024): real lean drafts (301 128 words / 8 S facts, 131 136 / 6, 231 144 / 8) were
  faithful but below the old `recap` 150 and `market` 200 minimums; lowered to 120 and 140 (upper bounds and the
  length gate unchanged), regression test in `config.rs`, and `verify --story <ID>` for re-checking one draft.
  Story 301 re-verified `verified` after the calibration (90 s, 1 attempt).
- Weekly KB backup + private mirror (ADRs 023/026): `newsroom-kb-backup.timer` installed and enabled 2026-12-15
  (Sundays 09:00 Europe/Madrid, `Persistent=true`); `scripts/kb/backup.sh` keeps the newest 8 tarballs in
  `~/backups/`, and `scripts/kb/push.sh` mirrors `kb/` to the private GitHub repo `pepeajc/newsroom-kb`
  (mirror clone at `~/.local/share/newsroom-kb-mirror`, first snapshot pushed 2026-12-15).
- Re-verified the 2026-12-14 open drafts with the updated verifier (2026-12-15): 298 `verified` (0/9),
  308 `verified` (0/14, table header skipped), 309 `verified` after 1 retry (attribution fix, 0/12; "Wemby" via KB).
  Only 301 stays `needs_review`, by the length gate (128 words, `recap` range 150–500), 0/7 sentence issues.
  Next `run` publishes 4 ready + 1 `needs_review`.
- Timer live: `newsroom.timer` enabled 2026-12-13; runs 2026-12-14 10:17 and 12:23 (`journalctl --user -u newsroom.service`).
- Verifier strictness (2026-12-14, ADR 017/018 amendments): B now sees the sheet headline (`t1`) and the event date
  (`d1`); A takes proper-noun vocabulary from the area KB ("Wemby"); B skips Markdown table headers (story 308); a
  draft outside its writer's `word_range` is `needs_review`, not retried (story 301, 128 words).
  Batteries: main 9/9 traps + 0/2 false alarms, headlines 1/1 + 0/1 (`docs/notes/verifier-headlines.md`,
  `verifier-followups.md`). 139 tests green.
- Dashboard (ADR 021): `serve [--port 8787]` — timer state, schedule, next/last run, stages with models, counts,
  ready drafts, journal tail; Install/Enable/Disable/Run now/Stop. Loopback only, Host + Origin + token checks.
- First live `run --area nba` (2026-12-12): all stages ok; 59 stories evaluated, 5 approved, 5 drafts all
  `verified` (verify 59–306 s each); totals 8 ready + 1 `needs_review` (`docs/notes/first-live-run.md`).
- 139 tests green (synthetic fixtures in `tests/fixtures/`, wiremock), clippy clean.
- `README.md` rewritten (real requirements, pipeline commands, dashboard, scheduling, KB) — it had been frozen at
  Phase 1.
- Knowledge maintenance (ADR 022): `docs/README.md` index, `scripts/check.sh` (tests + clippy + config + docs) with a
  `pre-push` hook, `scripts/kb/backup.sh`, proposal-review convention (`docs/notes/kb-maintenance.md`); STATUS slimmed,
  phases 0–8 log in `docs/notes/history.md`.

## Next step
- **Embeds for noticias** (ADR 033): score 9-10 no longer needs one (2027-01-01). Watch `skipped` for the rest; if they keep dropping for lack of a
  known person, options are KB cards for executives (GMs) or a team-plus-keyword search; decide with the data.
0. **Feed v2 follow-up**: tell the app team the phase 3 defaults to confirm (embed title wording, `featured_player`
   = higher ESPN rating, captions in the source language or null, post `text` null because X disallows its oEmbed).
   Check the next morning export: `game` on crónicas, `featured_player` on pronósticos, embed anchors.
1. **Observation window closed** (3 mornings, `docs/notes/morning-runs-review.md`). Done 2026-12-18: A accepts
   headline quotes, deterministic quote repair (ADR 017 amendment), ADR 027 gaps closed (amendment). Still open from
   the review: all candidate fixes done (B second look and short-draft retry on 2026-12-23); watch `[short]` and
   "cleared on recheck" in the next reports. Rebuild with `cargo build --release` after code changes (the timer runs
   `target/release/newsroom`).
2. Cloud for `facts` (ADR 020 / `docs/notes/cloud.md`), only if the ADR 005 fact-sheet caps hurt in real use.
3. Optional Phase 8 items: both implemented in worktrees not merged/deployed yet (semantic dedup `semantic-dedup`
   branch, ADR 027 on that branch → renumber to **031**; box scores `box-scores` branch, ADR 027 there → renumber to
   **032**; main took 027 for manual approval, 028 for the digest and 029 for the duplicate guard). Phase 9
   (`tennis`) is scaffolded and inactive; next for it is the source review/activation (`docs/notes/sources-tennis.md`)
   and an initial KB import.
4. Known limits: stories already created are never merged with each other (ADR 013); title-case headlines skip the new
   nickname rule; an untranslated headline passes verification (the verifier is not a language checker, see
   `docs/notes/verifier-headlines.md`). Reviewed and triaged 2026-12-16 in `docs/notes/known-limits.md`; each has a
   concrete fix sketch but waits until the morning runs are observed.

### Work order while waiting for timer runs (agreed 2026-12-15)
1. Writer length issue — **done 2026-12-15** (ADR 024).
2. Prepare Phase 9 (second area) from `_template/` with sources `active = false` until reviewed — **scaffold done
   2026-12-15** (tennis, ADR 025); source review/activation pending.
3. Off-machine KB backup copy — **done 2026-12-15** (private GitHub repo `pepeajc/newsroom-kb`, ADR 026).
4. Optional Phase 8 items in a branch/worktree (box scores as S source, semantic dedup) — **both implemented
   2026-12-15** in worktrees; not deployed until the morning runs are observed (merge order: `semantic-dedup`, then
   `box-scores`; their ADRs become 031 and 032).
5. Minor cleanup — **done 2026-12-16** (backup rotation test, dashboard backup-timer status, known limits note).
Do not touch the verifier prompt or the ensemble (ADR 005) until 2–3 mornings of runs have been observed.

## Blockers / open questions
- Area KB data (`kb/nba/`, `kb/_proposals/nba/`) is local only (git-ignored, ADR 011); weekly local backups
  (ADR 023) and the private GitHub mirror `pepeajc/newsroom-kb` (ADR 026) cover it. A fresh clone of the main repo
  still has no NBA cards; restore from the mirror or a tarball.
- More sources (Fox Sports etc.): deferred by the user on 2026-12-07; current 5 sources are enough to start.
  Revisit after real use (see `docs/notes/sources-nba.md`).
- Cloud: `facts` is the next candidate (to drop the ADR 005 caps that exist because the local model
  truncates), not the verifier (measured worse: 0/6 vs 3/6, see `docs/notes/cloud.md`). The editor stays
  local (already 3/3 on format); writers unmeasured. Also open: per-source opt-out before sending a body to
  a third party.
