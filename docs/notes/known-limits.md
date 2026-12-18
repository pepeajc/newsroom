# Known limits — review (2026-12-16)

Triage of the open limits listed in `docs/STATUS.md` after the 2026-12-14/15 verifier and grouping fixes. None
blocks the daily timer; all three are small, separate follow-ups rather than cleanup changes.

## 1. Existing stories are never merged with each other

- **What happens:** `Db::store_item` joins a new article to an existing story; it never merges two stories
  (ADR 013). Duplicates created before a grouping fix stay separate (e.g. the 2026-12-12 NBA Cup final stories 241
  and 274). Semantic dedup (worktree `semantic-dedup`, ADR 027) only helps new articles join the right story.
- **Why not in this cleanup:** a merge needs deciding which story survives, moving articles, fact sheets, drafts
  and published files, and should be reviewed by a person; silent automatic merging can hide a story.
- **If it recurs:** add a human-run report/tool over recent multi-article stories (same teams/similar titles) and a
  reviewed merge command; do not merge inside `fetch`.

## 2. Title-case headlines skip opponent-nickname confirmation

- **What happens:** `AliasIndex::team_opponent_confirms` (`src/kb.rs`) counts an ambiguous team nickname like
  "Spurs" when another team is named, but deliberately skips when the next word is capitalised ("Magic Johnson").
  In a Title Case headline every word is capitalised, so that guard rejects the nickname even with the opponent
  present; grouping can miss a cross-source join. Verification itself is unaffected (the KB vocabulary is separate).
- **Why not now:** grouping affects story assignment; we are still observing the morning timer runs after the
  2026-12-14/15 changes.
- **Fix sketch:** detect an all-title-case line and relax the next-word-capitalised guard for it, with unit tests on
  "Celtics Stifle Listless Spurs" vs "Magic Johnson"; replay against stored titles to count new merges.

## 3. An untranslated headline passes verification

- **What happens:** Verification B accepts a title that matches `t1` as translation *or* original; the verifier is
  not a language checker. Story 309 had an English title in a Spanish body and passed the title check
  (`docs/notes/verifier-headlines.md`). Faithfulness rule 8 and the writer skills now ask for a translated headline.
- **Why not now:** the verifier prompt is frozen while the morning runs are observed; a naive stop-word heuristic
  can false-positive on proper nouns and league names.
- **Fix sketch:** deterministic check comparing the draft title with `factual_headline` when the output language
  differs (stop-word fraction), behind an off switch; measure on `verifier_headlines.toml` and live drafts first.

## 4. A bare surname alias matches inside another person's name (added 2026-12-18)
- **Seen:** story 433 (Brunson, AP award) mentions «Michael Jordan»; the KB tagger matched the alias «Jordan» of
  **DeAndre Jordan** and the sheet got K facts k17/k18 (Pelicans roster). See `morning-runs-review.md`.
- **Impact:** noise in K facts; a writer could state a wrong team for a person who is not in the story.
- **Fix sketch:** in the Aho-Corasick tagger, drop a surname-only match when it is directly preceded by a
  capitalised word that is not part of a known alias of the same card (i.e. it is someone else's full name), or
  mark surname-only aliases as `ambiguous` unless the card is the only one sharing that surname.
