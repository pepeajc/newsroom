# Scheduling the daily run

User units in `deploy/systemd/` (no root needed; paths assume the repo at `~/Escritorio/Proyectos/editoralMultiAgent`,
edit `WorkingDirectory`/`ExecStart` if it moves).

```
cargo build --release
mkdir -p ~/.config/systemd/user
cp deploy/systemd/newsroom.{service,timer} ~/.config/systemd/user/
cp deploy/systemd/newsroom-kb-backup.{service,timer} ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now newsroom.timer newsroom-kb-backup.timer
systemctl --user list-timers                   # next runs
systemctl --user start newsroom.service         # run now
journalctl --user -u newsroom.service -e        # summary of the last run
loginctl enable-linger $USER                    # optional: run even when not logged in
```

`newsroom-kb-backup.timer` is independent of the pipeline: every Sunday at 09:00 Europe/Madrid it backs up `kb/`
into `~/backups/` (persistent, newest 8 tarballs kept, ADR 023) and mirrors it to the private GitHub repo
`pepeajc/newsroom-kb` (ADR 026). See `docs/notes/kb-maintenance.md` for rotation and restore.

- `Persistent=true`: a run missed while the machine was off happens at the next boot.
- `Ollama` is a system service; `run` pings it and skips the LLM stages (reported in the summary) if it is down.
  Fetch and publish still run, and the next run resumes the pending work.
- Exit code is non-zero when any stage failed, so `systemctl --user status newsroom.service` shows `failed`.
- Output: `output/<area>/<date>/ready/` (verified, publishable) and `INDEX.md` (ready / needs review).

## Dashboard
`newsroom serve [--port 8787]` serves http://127.0.0.1:8787: timer state, schedule, next run, last run, the stages the
run executes (with the model of each), article/draft counts, ready drafts, the weekly KB backup timer/service state
and the log tail. Buttons: install the units
(written with this repo's path), enable/disable the timer, run now, stop. It is a foreground process that nothing
starts for you; README §Dashboard has the background launch (`nohup`), how to stop it safely and the SSH tunnel
recipe for remote access. See ADR 021.
