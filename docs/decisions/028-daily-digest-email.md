# 028 — Daily digest email

- **Date:** 2026-12-18
- **Status:** accepted
- **Related:** ADR 019 (publish), ADR 021 (dashboard), ADR 027 (manual approval/rejection)

## Context
`publish` only copies drafts to `output/<area>/<day>/ready/`; nothing leaves the machine, but the goal is to send
the day's content every morning. The run finishes around 08:00 and humans need a window to approve or reject
`needs_review` drafts before anything is sent.

## Decision
- New command `newsroom deliver [--area] [--day] [--dry-run] [--force]` and module `deliver.rs`: collects the
  day's `verified` + `approved_manual` drafts (never `needs_review`, `pending` or `rejected`), groups them by
  **section**, renders one HTML + plain-text email and saves it as `digest.html` / `digest.txt` in the day folder.
- Sections are configuration, not code: each writer declares `section` in `profiles.toml` (default "News") and
  `[delivery].section_order` fixes the order. NBA: Resúmenes (recap), Noticias (market), Análisis, Para entender;
  "Previas" is reserved for the preview writer (pending).
- Separate timer `newsroom-deliver.timer` at 08:30 and again at 11:30 Europe/Madrid (the second pass only sends
  late approvals; `Persistent=true`), installed and enabled with
  the daily one from the dashboard. It is a second step, not a stage of `run`, to leave the review window.
- Idempotent **per draft** (amended 2026-12-18; first version was per day): `delivered_items` (migration 5) remembers
  which (story, writer) drafts a digest carried and `deliveries` (migration 4) the last send. A later call the same
  day sends only drafts approved since, as an **update** (subject suffix `update_label`, saved as
  `digest-update.html`); nothing new = no email; `--force` sends everything again. Nothing is recorded on a dry
  run or when the API fails (the command then exits non-zero).
- Transports: `resend` (HTTPS API through the existing `reqwest`, key read from the environment variable named by
  `api_key_env`, loaded from `env.local` like ADR 020, never from `config/`) and `file` (digest only written).
- **Disabled by default**: `[delivery].enabled = false`, recipients empty. Enabling validates transport,
  recipients and sender in `config.rs`. Lead images are hotlinked only with `images = true` (rights stay with
  the source).
- Dashboard: "Preview digest" (`GET /api/digest/<area>`), sent/not-sent state and "Send digest now / again"
  (`POST /api/deliver`) in the edition strip; a "Digest email" card for the timer.

## Alternatives considered
- SMTP (`lettre`) — new dependency plus credentials for a mail server; the HTTP API needs a key only.
- Sending from inside `run` — would mail before a human could review `needs_review` drafts.
- Markdown crate for the HTML — a small block/inline converter covers what the writers produce
  (headings, paragraphs, lists, tables, bold/italic, links) and escapes everything else.

## Consequences
- Until the user sets `to`, `from` and `RESEND_API_KEY` and flips `enabled`, the timer only writes the digest.
- Drafts approved after 08:30 go out in the 11:30 update, or at once with "Send update" in the dashboard; one
  approved after 11:30 waits for the next send. A draft edited or rejected after it was sent is not re-sent/retracted.
- A sender domain must be verified with the provider before real sends work.

## Amendment: JSON export for another app (2026-12-18)
The email is for people; a second consumer app needs structured data, so the export is separate and sends nothing:
`newsroom export --area <id> [--day D]` writes `output/<area>/<day>/export.json`, and the dashboard serves the same
document (`GET /api/export/<area>?day=`, "Download JSON" in the edition strip). It carries the day's `verified` +
`approved_manual` drafts (whole day, independent of delivery state): id, section, title, `body_markdown`, sources,
`image` and the full `media` list (`image`/`youtube`/`tweet`).
- **An image is mandatory**: drafts without one are left out and listed in `skipped_no_image`.
- **Tweet and YouTube are wanted but never invented**: they exist only when the source article carried them, so the
  document reports `coverage` (`has_tweet`, `has_youtube`, `has_tweet_and_youtube`, counts) and each item has `has.*`.
  Making selection prefer stories with embeds is a possible follow-up.
- **The email carries the JSON**: every digest and update has the day's `export.json` attached
  (`newsroom-<area>-<day>.json`, whole day, same document as above, base64 in the Resend `attachments` field) and
  it is also written to `output/<area>/<day>/export.json`. An update therefore attaches the whole day again;
  consumers should key on each item's `id`.

## Amendment: feed v2, phase 1 — piece typing, clean media and embeds (2026-12-22)
The consumer app (ContentCreator → Contentful) asked for a richer feed ("schema_version 2": piece type, teams, game,
embeds with text and anchor, image metadata). Phase 1 ships what we can fill from data we already hold; nothing is
guessed, so fields we cannot fill are left out rather than defaulted.
- **`piece_type` / `subtype` per item**, from area config `[export]` (no area words in code): writer rule, then
  category rule, then `default`. A rule may need a source kind (`requires_source`): NBA `games` is a `cronica` only
  if the story holds an ESPN box score (`results`), `previews` a `pronostico` only with a scoreboard item
  (`schedule`); otherwise `default` (`noticia/general`). `rumour_subtype` is per rule, so an attributed injury
  report stays `lesiones` while a market rumour becomes `rumores`. Validated in `config.rs`.
- **`requires_source` on writer profiles**: `write` skips a writer whose story has no item of that kind. The NBA
  `preview` writer needs `schedule` (story 673, a Josh Hart trade quote, was routed to it).
- **`image_optional`**: piece types exported without a cover (`pronostico`); others are still skipped and listed.
- **`media` carries images only**, deduplicated, each with `role` (`cover` = the item's `image`, else `body`);
  tweets/videos go only in `embeds`, which are deduplicated (683 had the same tweet twice) and carry `id` (`e1`…)
  and `kind`.
- **`schema_version` stays 1** until `teams` and `game` exist (phase 2: structured game data from the ESPN box
  score/scoreboard, team `abbr`/official name on KB cards, the pronóstico slug). Phase 3: embed text/author and a
  literal `anchor`, image credit/size when the source gives them, `featured_player` by an objective rule.

## Amendment: feed v2, phase 2 — game, teams, pronóstico slug; schema_version 2 (2026-12-23)
- **Game data is stored structured** with its article (`articles.game_json`, migration): ESPN event id, US calendar
  day (`America/New_York`; fixed UTC-5 if the tz database is missing), start in UTC, arena, city, status
  (`scheduled` from the scoreboard, `final` from the box score), home/away team name, ESPN abbreviation and score.
  Articles stored before this get it when their source lists them again (only where `game_json` is NULL).
- **`game`**: a piece whose matched `[export]` rule has `requires_source` takes the game of the story's article of
  that kind (box score for a crónica, scoreboard for a pronóstico; scores only when `final`); other pieces `null`.
- **`teams`** (always present, may be empty): game pieces = the game's two teams, home first, `side` home/away;
  other pieces = KB teams named in the title, then the one `plays_for` team (event date) of each player named in
  the title, `side: null`. Teams named only in the body are not "what the piece is about". Name/abbr come from the
  KB team card (`official_name`, else `name`; `abbr`), matched by the feed's name or an alias; without a card, the
  feed's own values. No KB, no title teams.
- **KB team cards** gain optional `abbr` (2–4 uppercase letters, unique) and `official_name` (only when it differs
  from `name`: "LA Clippers"); both team-only. The NBA tricodes were added to the local cards (git-ignored data).
- **Slug templates** per piece type in area config (`[export] slugs`, placeholders `{home} {away} {day} {month}
  {year}`, `month_names` in the output language; validated). `{home}`/`{away}` = last word of the team name
  ("bucks", "magic"); the date is the game day. NBA: `nba-pronostico-{home}-vs-{away}-{day}-{month}-{year}`.
  A piece without a game keeps the title slug.
- **`featured_player` is `null`** until phase 3 gives it an objective rule; the key is present for the consumer.
- **`schema_version` is 2** when the area types pieces (`[export] piece_types`), 1 otherwise.
