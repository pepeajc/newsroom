//! `run`: the daily pipeline for every active area (Phase 8, ADR 019).
//! Resumable by construction: each stage works on what the database says is pending, so a re-run after a
//! crash (or a second run the same day) only does the missing work. A failing stage is reported and the
//! next one still runs; a failing area never stops the others.

use anyhow::Result;
use jiff::civil::Date;
use std::path::Path;

/// The roster check runs when the newest report is at least this many days old.
pub const ROSTER_CHECK_EVERY_DAYS: i64 = 7;

/// Outcome of one stage for one area.
#[derive(Debug)]
pub struct StageResult {
    pub name: &'static str,
    pub outcome: Outcome,
}

#[derive(Debug)]
pub enum Outcome {
    Ok,
    Skipped(String),
    Failed(String),
}

impl StageResult {
    pub fn from(name: &'static str, r: Result<()>) -> Self {
        let outcome = match r {
            Ok(()) => Outcome::Ok,
            Err(e) => Outcome::Failed(format!("{e:#}")),
        };
        Self { name, outcome }
    }

    pub fn skipped(name: &'static str, why: &str) -> Self {
        Self {
            name,
            outcome: Outcome::Skipped(why.to_string()),
        }
    }

    pub fn failed(&self) -> bool {
        matches!(self.outcome, Outcome::Failed(_))
    }
}

/// Date of the newest `rosters-<date>.md` report in `kb/_proposals/<area>/`.
pub fn last_roster_report(root: &Path, area: &str) -> Option<Date> {
    let dir = root.join("kb/_proposals").join(area);
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| {
            let name = e.ok()?.file_name().to_string_lossy().into_owned();
            name.strip_prefix("rosters-")?
                .strip_suffix(".md")?
                .parse::<Date>()
                .ok()
        })
        .max()
}

/// Whether the weekly roster check is due on `today`.
pub fn roster_check_due(last: Option<Date>, today: Date) -> bool {
    match last {
        None => true,
        Some(d) => (today - d).get_days() >= ROSTER_CHECK_EVERY_DAYS as i32,
    }
}

/// One-line-per-area text for the final summary.
pub fn render_area_summary(
    area: &str,
    stages: &[StageResult],
    states: &[(String, usize)],
    drafts: &[(String, usize)],
) -> String {
    let fmt = |v: &[(String, usize)]| {
        if v.is_empty() {
            "none".to_string()
        } else {
            v.iter()
                .map(|(k, n)| format!("{k} {n}"))
                .collect::<Vec<_>>()
                .join(", ")
        }
    };
    let mut out = format!("## {area}\n");
    for s in stages {
        let line = match &s.outcome {
            Outcome::Ok => "ok".to_string(),
            Outcome::Skipped(why) => format!("skipped ({why})"),
            Outcome::Failed(e) => format!("FAILED: {}", e.lines().next().unwrap_or("")),
        };
        out.push_str(&format!("- {}: {line}\n", s.name));
    }
    out.push_str(&format!("Articles: {}\n", fmt(states)));
    out.push_str(&format!("Drafts: {}\n", fmt(drafts)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Date {
        s.parse().unwrap()
    }

    #[test]
    fn roster_check_is_weekly() {
        assert!(roster_check_due(None, d("2026-12-11")));
        assert!(!roster_check_due(Some(d("2026-12-08")), d("2026-12-11")));
        assert!(roster_check_due(Some(d("2026-12-04")), d("2026-12-11")));
    }

    #[test]
    fn finds_newest_roster_report() {
        let root = std::env::temp_dir().join(format!("newsroom-pipe-{}", std::process::id()));
        let dir = root.join("kb/_proposals/nba");
        std::fs::create_dir_all(&dir).unwrap();
        for f in [
            "rosters-2026-12-01.md",
            "rosters-2026-12-08.md",
            "import-2026-12-09.md",
        ] {
            std::fs::write(dir.join(f), "").unwrap();
        }
        assert_eq!(last_roster_report(&root, "nba"), Some(d("2026-12-08")));
        assert_eq!(last_roster_report(&root, "other"), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn summary_lists_stage_outcomes() {
        let stages = vec![
            StageResult::from("fetch", Ok(())),
            StageResult::from("evaluate", Err(anyhow::anyhow!("boom\nmore"))),
            StageResult::skipped("facts", "Ollama not reachable"),
        ];
        let text = render_area_summary("nba", &stages, &[("approved".into(), 2)], &[]);
        assert!(text.contains("- fetch: ok"));
        assert!(text.contains("- evaluate: FAILED: boom"));
        assert!(text.contains("skipped (Ollama not reachable)"));
        assert!(text.contains("Articles: approved 2") && text.contains("Drafts: none"));
        assert!(stages[1].failed() && !stages[0].failed());
    }
}
