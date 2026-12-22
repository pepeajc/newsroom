# Corrections to delivered digests: design idea (2026-12-22, not built)

Why: two drafts with factual errors went out in a digest (568 on 2026-12-19, the 628 explainer on 2026-12-21) and the
only way to say so was a hand-written email. For now the decision is **no correction email**: the app learns from the
error (verification incidents, ADRs 014/017) and the owner tells readers by hand if needed. This note records how to
make the app do it later, tied clearly to what was sent.

## What is missing today
- `deliveries` keeps one row per (area, day) with an **item count**, not the items. The app cannot answer "which drafts
  were in the digest of the 21st". The item ids exist only in the day's `export.json` (`<area>-<day>-<story>-<writer>`),
  which is rewritten when the day is republished.
- Rejecting a draft (`rejected`) does not know whether it was ever delivered.
- Resend returns an email id per send; it is not stored.

## Proposal
1. **Remember what was sent.** New table `delivery_items(delivery_id, story_id, writer_id, title, file_path)` filled by
   `deliver` in the same transaction as the `deliveries` row, plus the Resend email id and the exact subject in
   `deliveries`. One migration, no behaviour change.
2. **Flag delivered drafts that get rejected.** When a draft that appears in `delivery_items` is rejected (dashboard or
   `reject` API), the dashboard asks for a one-line **correction note** ("the winner was Dallas, not the Sixers") and
   stores it as a pending `corrections` row (`delivery_id`, `story_id`, `writer_id`, `note`, `sent_at` null). Rejecting
   something never delivered works exactly as today.
3. **Send it as a separate notice, linked to the original.** `newsroom correct --area nba [--dry-run]` builds one email
   from every pending correction:
   - Subject: `Newsroom · Corrección · digest del <day>` (prefix from `[delivery]`), so it sorts next to the original.
   - Body, per item: the title exactly as sent, the day and subject of the original digest, the note, and "retirada".
     No re-publication of the wrong text.
   - Threading: send the original digest with our own `Message-ID` header and the correction with `In-Reply-To` and
     `References` pointing at it, so mail clients show it in the same conversation. If the original predates the
     change, fall back to the subject line.
   - Marks the rows sent (idempotent, like `deliver`); a `--dry-run` writes `correction.html` only.
4. **Never automatic.** Same rule as the rest of the pipeline's outward actions: the owner runs it (or presses a button
   in the dashboard), and the note text is written or approved by a person. Nothing leaves without that.

## Alternatives rejected
- Resend the whole digest with `deliver --force`: repeats the items that were fine.
- Edit the note from the fact sheet automatically: it would be generated text claiming what was wrong, the kind of
  inference the zero-invention rule forbids for readers.

## Size
Migration + `deliver` change, `corrections` table + dashboard prompt, `correct` command, tests: one phase. Do it when a
second reader or a second correction makes the hand-written email a recurring cost.
