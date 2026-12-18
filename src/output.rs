//! Publishable output (Phase 8, ADR 019): only `verified` (or human-approved) drafts are copied to `ready/`; `needs_review`
//! drafts stay in the work folder. Each day folder gets an `INDEX.md` listing both groups.

use crate::db::{Db, DraftRow};
use anyhow::{Context, Result};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

/// What `publish` did for one area.
#[derive(Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct Published {
    pub ready: usize,
    pub needs_review: usize,
    pub pending: usize,
    /// Copies removed because the draft is no longer `verified`.
    pub removed: usize,
}

/// Syncs `ready/` and `INDEX.md` of every day folder that holds drafts of `area`. Idempotent.
pub fn publish(root: &Path, db: &Db, area: &str) -> Result<Published> {
    let mut days: BTreeMap<PathBuf, Vec<DraftRow>> = BTreeMap::new();
    for row in db.drafts_of_area(area, false)? {
        let dir = Path::new(&row.file_path)
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        days.entry(dir).or_default().push(row);
    }
    let mut total = Published::default();
    for (dir, rows) in days {
        let day = root.join(&dir);
        let ready_dir = day.join("ready");
        let mut ready_names = Vec::new();
        let mut index = String::new();
        let (mut ready, mut review, mut pending) = (Vec::new(), Vec::new(), Vec::new());
        for row in &rows {
            let name = file_name(&row.file_path);
            match row.verification.as_str() {
                "verified" | "approved_manual" => {
                    let src = root.join(&row.file_path);
                    fs::create_dir_all(&ready_dir)?;
                    fs::copy(&src, ready_dir.join(&name))
                        .with_context(|| format!("cannot copy {}", src.display()))?;
                    ready_names.push(name.clone());
                    ready.push(row);
                }
                "needs_review" => review.push(row),
                // A human rejection (ADR 027): not published, not listed; any copy in ready/ is removed below.
                "rejected" => {}
                _ => pending.push(row),
            }
        }
        total.removed += remove_stale(&ready_dir, &ready_names)?;
        total.ready += ready.len();
        total.needs_review += review.len();
        total.pending += pending.len();
        let _ = writeln!(
            index,
            "# {area} — {}\n",
            dir.file_name()
                .map_or_else(String::new, |d| d.to_string_lossy().into_owned())
        );
        for (title, list, link) in [
            ("Ready to publish", &ready, "ready/"),
            ("Needs human review", &review, ""),
            ("Not verified yet", &pending, ""),
        ] {
            if list.is_empty() {
                continue;
            }
            let _ = writeln!(index, "## {title}\n");
            for row in list {
                let name = file_name(&row.file_path);
                let _ = writeln!(index, "- [{name}]({link}{name}) — {}", row.writer_id);
            }
            index.push('\n');
        }
        fs::create_dir_all(&day)?;
        fs::write(day.join("INDEX.md"), index)?;
    }
    Ok(total)
}

fn file_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

/// Deletes `.md` files of `dir` that are not in `keep`; returns how many.
fn remove_stale(dir: &Path, keep: &[String]) -> Result<usize> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Ok(0);
    };
    let mut removed = 0;
    for e in entries {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        if name.ends_with(".md") && !keep.contains(&name) {
            fs::remove_file(e.path())?;
            removed += 1;
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(db: &Db, root: &Path, story: i64, writer: &str, status: &str) {
        let rel = format!("output/nba/2026-12-11/{story}-x--{writer}.md");
        fs::create_dir_all(root.join("output/nba/2026-12-11")).unwrap();
        fs::write(root.join(&rel), "---\ntitle: t\n---\n\n# t\n\nbody\n").unwrap();
        db.test_insert_draft(story, writer, &rel, status).unwrap();
    }

    #[test]
    fn only_verified_drafts_are_published_and_stale_copies_removed() {
        let root = std::env::temp_dir().join(format!("newsroom-out-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let db = Db::open_in_memory().unwrap();
        draft(&db, &root, 1, "recap", "verified");
        draft(&db, &root, 2, "analyst", "needs_review");
        draft(&db, &root, 3, "market", "pending");
        let p = publish(&root, &db, "nba").unwrap();
        assert_eq!(
            (p.ready, p.needs_review, p.pending, p.removed),
            (1, 1, 1, 0)
        );
        let day = root.join("output/nba/2026-12-11");
        assert!(day.join("ready/1-x--recap.md").exists());
        assert!(!day.join("ready/2-x--analyst.md").exists());
        let index = fs::read_to_string(day.join("INDEX.md")).unwrap();
        assert!(index.contains("Ready to publish") && index.contains("Needs human review"));

        // A human rejection removes the copy and the draft is not counted anywhere.
        db.set_verification(2, "analyst", "approved_manual")
            .unwrap();
        publish(&root, &db, "nba").unwrap();
        assert!(day.join("ready/2-x--analyst.md").exists());
        db.set_verification(2, "analyst", "rejected").unwrap();
        let p = publish(&root, &db, "nba").unwrap();
        assert_eq!((p.ready, p.needs_review, p.removed), (1, 0, 1));
        assert!(!day.join("ready/2-x--analyst.md").exists());
        let index = fs::read_to_string(day.join("INDEX.md")).unwrap();
        assert!(!index.contains("2-x--analyst"));

        // A later verification downgrades the draft: the copy disappears.
        db.save_verification(1, "recap", "needs_review", 2, "{}")
            .unwrap();
        let p = publish(&root, &db, "nba").unwrap();
        assert_eq!((p.ready, p.removed), (0, 1));
        assert!(!day.join("ready/1-x--recap.md").exists());
        let _ = fs::remove_dir_all(&root);
    }
}
