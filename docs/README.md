# Documentation map

Everything under `docs/` is in English, like the rest of the repo (ADR 003). This page is the index: if you
add a document, add a line here. `scripts/check_docs.py` fails when a file under `docs/` (outside `archive/`)
is not linked from this page, so nothing gets lost.

Start with [`STATUS.md`](STATUS.md) (current phase and next step). The design source of truth is
[`PLAN.md`](PLAN.md); the rules for agents are in [`../AGENTS.md`](../AGENTS.md).

## Decisions (ADRs)

One file per non-trivial decision: context, decision, alternatives, consequences. `000-template.md` is the
template for the next one.

| ADR | Decision |
|---|---|
| [001](decisions/001-strict-grounding-fact-sheet.md) | Strict grounding via a verified fact sheet |
| [002](decisions/002-multi-area-by-configuration.md) | Multi-area by configuration |
| [003](decisions/003-english-repo-spanish-output.md) | English repo, Spanish output |
| [004](decisions/004-agent-instructions-for-claude-code-and-opencode.md) | Agent instructions shared by Claude Code and opencode |
| [005](decisions/005-models-and-fact-sheet-rules.md) | Models per role and fact-sheet/verifier rules from the Phase 0 benchmark |
| [006](decisions/006-fetcher-design.md) | Fetcher design: own body extraction, jiff, robots policy |
| [007](decisions/007-persistence-and-dedup.md) | Persistence and dedup: URL key, title-token story grouping |
| [008](decisions/008-prefilter-and-editor.md) | Prefilter and editor agent |
| [009](decisions/009-kb-data-sources.md) | KB data sources (import and roster validation) |
| [010](decisions/010-kb-cards-and-matching.md) | KB card format, entity matching and temporal graph |
| [011](decisions/011-player-import.md) | Player import: NBA.com rosters + Wikidata, `kb import` contract |
| [012](decisions/012-roster-check.md) | Roster check (`kb check-rosters`) |
| [013](decisions/013-entity-story-grouping.md) | Story grouping by KB entities and mutually confirming ambiguous terms |
| [014](decisions/014-facts-agent.md) | Facts agent: checks in code, nothing the model says is trusted |
| [015](decisions/015-k-facts.md) | K facts: KB knowledge injected as deterministic facts |
| [016](decisions/016-writers-run.md) | `write`: routed writers, compact sheet view, drafts with front matter |
| [017](decisions/017-verification-a.md) | Verification A: deterministic draft checks |
| [018](decisions/018-verification-b-and-correction.md) | Verification B, correction loop and trap battery |
| [019](decisions/019-run-output-scheduling.md) | `run`, publishable output and scheduling |
| [020](decisions/020-cloud-provider.md) | Optional cloud backend (OpenAI-compatible), local stays the default |
| [021](decisions/021-dashboard.md) | Local dashboard (`serve`) |
| [022](decisions/022-documentation-upkeep.md) | Documentation upkeep: index, drift checks, KB backup |
| [023](decisions/023-scheduled-kb-backup.md) | Scheduled local KB backup with rotation |
| [024](decisions/024-writer-length-ranges.md) | Writer length ranges calibrated to lean fact sheets |
| [025](decisions/025-tennis-area.md) | Second area: tennis (ATP/WTA), prepared inactive |
| [026](decisions/026-private-kb-mirror.md) | Private GitHub mirror of the local-only KB |
| [027](decisions/027-manual-approval.md) | Manual approval of drafts from the dashboard (`approved_manual`) |
| [028-daily-digest-email.md](decisions/028-daily-digest-email.md) | Daily digest email: `deliver`, sections, 08:30 timer, idempotent, disabled by default |
| [029-selection-duplicate-guard.md](decisions/029-selection-duplicate-guard.md) | Daily selection skips a second report of the same single-subject event (same category, shared person) |
| [030-game-previews.md](decisions/030-game-previews.md) | Previews: category `previews` + writer `preview` from RSS + ESPN scoreboard calendar; NBA.com unusable (403) |
| [031-game-chronicles.md](decisions/031-game-chronicles.md) | Game chronicles: ESPN box score per finished game (`kind = "results"`), quota `games = 8`, editor rule |
| [032-box-scores-new-story.md](decisions/032-box-scores-new-story.md) | Box scores always create a new story; never join preview stories (same teams, different events) |
| [033-youtube-videos.md](decisions/033-youtube-videos.md) | YouTube videos: official channels via Data API (RSS disallowed by robots.txt), matched to stories by KB entities, budgeted search for noticias |
| [034-chronicles-first-pass.md](decisions/034-chronicles-first-pass.md) | `run` writes the game chronicles first (`first_pass`), then everything else; 06:30 timer |
| [035-wait-and-retry.md](decisions/035-wait-and-retry.md) | `run` and `deliver` wait for network/Ollama; systemd retries failures |
| [036-always-pass-sources.md](decisions/036-always-pass-sources.md) | Scoreboard games pass whatever the editor scores (`always_pass`); the score only ranks |
| [037-same-event-model-check.md](decisions/037-same-event-model-check.md) | The editor model finds and confirms repeated events before a story is approved |
| [038-final-score-checks.md](decisions/038-final-score-checks.md) | Final scores checked in code: winner's points first, and against the stored box score |
| [000](decisions/000-template.md) | Template for the next ADR |

## Notes

Working knowledge that is not obvious from the code: measurements, gotchas, guides and the step-by-step
plans of finished phases (kept for history).

| Note | What it covers |
|---|---|
| [benchmarks.md](notes/benchmarks.md) | Phase 0 model benchmark: candidates, tokens/s, JSON validity, decisions |
| [cloud.md](notes/cloud.md) | Cloudflare Workers AI backend: setup, cost, verifier comparison |
| [dashboard-improvements.md](notes/dashboard-improvements.md) | Dashboard improvement plan (phases A–D) |
| [dashboard-phase-a.md](notes/dashboard-phase-a.md) | Dashboard A: approval queue, full draft view, run history |
| [dashboard-phase-b.md](notes/dashboard-phase-b.md) | Dashboard B: multimedia extraction (og:image, YouTube, X) and display |
| [dashboard-phase-c.md](notes/dashboard-phase-c.md) | Dashboard C: live pipeline progress (`data/pipeline-progress.json`) |
| [dashboard-phase-d.md](notes/dashboard-phase-d.md) | Dashboard D: kanban view of stories by stage |
| [dev-environment.md](notes/dev-environment.md) | Machine, GPU, toolchain |
| [espn-api.md](notes/espn-api.md) | ESPN scoreboard API for previews, US-day quirk, fields used, and how the sister website `cms-contentful-app` uses ESPN and consumes the export |
| [editor-eval.md](notes/editor-eval.md) | Labelled set and accuracy of the editor model |
| [first-live-run.md](notes/first-live-run.md) | What the first full `run` (2026-12-12) showed |
| [history.md](notes/history.md) | Done log of phases 0–8 (moved out of STATUS) |
| [kb-maintenance.md](notes/kb-maintenance.md) | KB backup, proposal review and roster-check cadence |
| [known-limits.md](notes/known-limits.md) | Triage of the open known limits (story merge, title-case nickname, headline language) |
| [morning-runs-review.md](notes/morning-runs-review.md) | Runs 2026-12-16/18: needs_review triage, verifier false alarms, candidate fixes |
| [new-area.md](notes/new-area.md) | How to add an area from `_template/` |
| [ollama.md](notes/ollama.md) | Ollama install, GPU detection, model handling |
| [phase5-plan.md](notes/phase5-plan.md) | Phase 5 (KB) step-by-step plan — CLOSED |
| [phase6-plan.md](notes/phase6-plan.md) | Phase 6 (facts + writers) step-by-step plan — CLOSED |
| [phase7-plan.md](notes/phase7-plan.md) | Phase 7 (verifier) step-by-step plan — CLOSED |
| [scheduling.md](notes/scheduling.md) | systemd timer, first install, dashboard |
| [sources-nba.md](notes/sources-nba.md) | NBA source survey: accepted and rejected, with reasons |
| [sources-tennis.md](notes/sources-tennis.md) | Tennis source candidates (inactive) and activation checklist |
| [verifier-headlines.md](notes/verifier-headlines.md) | Headline false positive: cause, fix and measurements |
| [verifier-followups.md](notes/verifier-followups.md) | Verifier false alarms: KB names, table headers, length gate (2026-12-14) |
| [corrections-design.md](notes/corrections-design.md) | Idea: correction notices tied to the delivered digest (not built, 2026-12-22) |
| [verification-incidents.md](notes/verification-incidents.md) | Procedure + log for errors that reach a draft (`/verification-incident`); first: Klay Thompson, story 568 |

## Archive

Superseded documents, kept frozen: [`archive/plan-v1-es.md`](archive/plan-v1-es.md) (v1 of the plan, Spanish)
and [`archive/filestructure-2026-12-06.txt`](archive/filestructure-2026-12-06.txt) (old tree snapshot).
