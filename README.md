# newsroom

A local multi-agent newsroom written in Rust, running on [Ollama](https://ollama.com).

Every day it fetches news (RSS/HTML), removes duplicates, lets an **editor** agent score and route each
story, builds a verified **fact sheet**, has specialised **writer** agents draft articles, and runs a
**verifier** that checks every claim before a draft is accepted.

The core rule is **zero invention**: drafts may only use the extracted source text and our own knowledge
base cards (`kb/`). The model's prior knowledge is used for language and style, never for facts.
Output is always a draft for human review.

Topics are organised as **areas** defined purely by configuration (`config/areas/<id>/` + `kb/<id>/`).
The first area is the NBA, with drafts written in Spanish.

> **Status:** phases 0–8 done (fetch → editor → facts → writers → verifier → automation + dashboard).
> See [`docs/STATUS.md`](docs/STATUS.md) for the current phase and next step, [`docs/PLAN.md`](docs/PLAN.md)
> for the full design and [`docs/decisions/`](docs/decisions/) for the ADRs.

## Requirements

- Rust (edition 2024) — `cargo` on `PATH` (`~/.cargo/env` if installed with rustup).
- [Ollama](https://ollama.com) with the models in `config/global.toml` (`[models]`), pulled beforehand:
  `ollama pull qwen3.5:4b` and `ollama pull gemma4-26b-a4b:q4km` (or whatever that file says).
  Only `fetch` and `publish` work without it.
- Optional cloud backend: credentials in `env.local` (git-ignored), see [`docs/notes/cloud.md`](docs/notes/cloud.md).

## Quick start

```bash
cargo test                                                  # unit tests
cargo run -- config check                                   # validate config/ and print a summary
cargo run -- fetch --area nba --dry-run --bodies 2           # see the listings without writing to the DB
cargo run -- write --area nba --writer recap --show-prompt   # inspect an assembled writer prompt
```

## Running the pipeline

Stages are resumable through the database (`data/news.db`), so they can be run one by one or all at once.
`run` executes the whole chain per area and publishes the result:

```bash
cargo run -- fetch    --area nba                        # store new items + group stories
cargo run -- evaluate --area nba --limit 10             # prefilter + editor (needs Ollama)
cargo run -- facts    --area nba --limit 1              # fact sheet for approved stories (~5 min each)
cargo run -- write    --area nba [--writer recap]       # drafts into output/<area>/<date>/
cargo run -- verify   --area nba [--all] [--story ID]   # check drafts, retry the writer if needed
cargo run -- run      --area nba [--dry-run]            # the same, end to end, plus publish
```

- Verified drafts are copied to `output/<area>/<date>/ready/` (with `INDEX.md`); everything else stays in
  the date folder as `needs_review` with a `.report.md`.
- `verify --no-llm` runs the deterministic checks only; `verify --area nba --labelled <file>` runs the trap
  battery without touching the DB.
- Quality checks: `evaluate --area nba --labelled tests/eval/nba/editor.toml`,
  `verify --area nba --labelled tests/eval/nba/verifier.toml`.

## Dashboard

`serve` starts a local web dashboard (plain HTTP on loopback, no dependencies) that shows the timer state,
the schedule, the stages of each area with their models, article/draft counts, the ready drafts and the
journal tail — and can install/enable/disable the systemd timer or start a run now.

```bash
cargo build --release               # the timer units need target/release/newsroom
./target/release/newsroom serve     # or: cargo run -- serve
# then open http://127.0.0.1:8787  (--port <n> to change it)
```

First run: click **Install timer** → **Enable**. The page polls the server every 10 s; `Ctrl+C` stops it
(the timer keeps working, the dashboard is not part of the timer). It binds `127.0.0.1` only.

### Keeping it running

`serve` is a foreground process: nothing starts it for you, and the timer does not restart it. To leave it up
while you keep using the terminal:

```bash
nohup ./target/release/newsroom serve >/tmp/newsroom-serve.log 2>&1 &
pgrep -af 'newsroom serve'          # the PID to stop later
```

The timer and the dashboard run the same `target/release/newsroom`, so a new `cargo build --release` replaces
the binary both of them use (restart the dashboard to pick it up).

Stop it with the button or `Ctrl+C` in the foreground. Avoid `pkill -f 'newsroom serve'` from a script or a
tool call: the pattern also matches that command's own command line and can kill the shell that runs it
(`docs/notes/first-live-run.md`); kill the PID instead.

### Remote access

The dashboard is loopback-only and validates `Host`/`Origin`, so it is not reachable from the LAN. From another
machine, tunnel it over SSH instead of binding a public interface:

```bash
ssh -L 8787:127.0.0.1:8787 user@host     # then open http://127.0.0.1:8787 locally
```

## Scheduling

A systemd user timer runs the pipeline at 06:30 (chronicles first, ADR 034) and 15:00 (Europe/Madrid, `Persistent=true`); the digests go out
at 09:00, 10:30, 11:30 and 17:00 (`newsroom-deliver.timer`, one email per content type). The units
live in `deploy/systemd/`; the dashboard writes them with this repo's path, or copy them by hand:

```bash
mkdir -p ~/.config/systemd/user
cp deploy/systemd/newsroom.{service,timer} ~/.config/systemd/user/
systemctl --user daemon-reload && systemctl --user enable --now newsroom.timer
systemctl --user list-timers newsroom.timer
journalctl --user -u newsroom.service -e
loginctl enable-linger $USER        # run even when the user is not logged in
```

Details and caveats: [`docs/notes/scheduling.md`](docs/notes/scheduling.md).

## Knowledge base

`kb/<area>/` holds Markdown cards (teams, coaches, players) with strict front matter, plus
`kb/relations.toml` rules. Cards are created by import (`kb import`, `scripts/kb/nba_players.py`) and
compared against public sources (`kb check-rosters`), never edited by the agents:

```bash
cargo run -- kb validate --area nba
cargo run -- kb search --area nba "Wembanyama Spurs"
cargo run -- kb proposals                           # list the compare-only reports
scripts/kb/backup.sh                                # dated tarball of kb/ → ~/backups/ (newest 8 kept)
scripts/kb/push.sh                                  # mirror kb/ to the private GitHub repo (ADR 026)
```

Area KB data is **local only** (git-ignored, ADR 011): a fresh clone has no cards, so back it up — the
`newsroom-kb-backup.timer` user timer does this weekly, creates a local tarball and mirrors `kb/` to the private
`pepeajc/newsroom-kb` repo (install with `deploy/systemd/newsroom-kb-backup.*`, ADRs 023/026). Reviewed
proposals are moved to `kb/_proposals/<area>/done/`; details in
[`docs/notes/kb-maintenance.md`](docs/notes/kb-maintenance.md).

## Layout

| Path | Contents |
|---|---|
| `src/` | Rust code (area-agnostic); `src/web/index.html` is the dashboard page |
| `config/` | `global.toml`, shared skills, per-area config, writers and prompts |
| `kb/` | knowledge base cards and relations (area data local only) |
| `system_prompts/` | shared prompts such as the faithfulness rules |
| `deploy/systemd/` | user timer and service units |
| `scripts/` | benchmark harness, KB import helpers |
| `docs/` | plan, status, ADRs (`decisions/`) and notes |
| `data/`, `output/` | SQLite database and drafts (git-ignored) |

## Development

`AGENTS.md` is the source of truth for agent instructions and lists every command; `CLAUDE.md` only imports
it. `docs/README.md` indexes the ADRs and notes.

Before committing, run the same checks the project requires:

```bash
scripts/check.sh                  # cargo test + clippy --all-targets + config check + docs + script tests
git config core.hooksPath .githooks   # once: the same script runs on git push
```

## License

[MIT](LICENSE)
