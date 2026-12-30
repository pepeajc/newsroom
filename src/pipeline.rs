//! `run`: the daily pipeline for every active area (Phase 8, ADR 019).
//! Resumable by construction: each stage works on what the database says is pending, so a re-run after a
//! crash (or a second run the same day) only does the missing work. A failing stage is reported and the
//! next one still runs; a failing area never stops the others.

use anyhow::Result;
use jiff::civil::Date;
use std::path::Path;
use std::time::Duration;

/// The roster check runs when the newest report is at least this many days old.
pub const ROSTER_CHECK_EVERY_DAYS: i64 = 7;

/// How long a scheduled command waits for the network or Ollama: the timers fire as soon as the machine boots or
/// resumes, before either is up (ADR 035).
pub const STARTUP_WAIT: Duration = Duration::from_secs(300);
pub const STARTUP_POLL: Duration = Duration::from_secs(5);

/// Polls `probe` until it answers true or `max` has passed; returns whether it did. Says so when it has to wait.
pub async fn wait_until(
    what: &str,
    max: Duration,
    every: Duration,
    probe: impl AsyncFn() -> bool,
) -> bool {
    let start = std::time::Instant::now();
    let mut announced = false;
    loop {
        if probe().await {
            if announced {
                println!("{what}: ready after {} s.", start.elapsed().as_secs());
            }
            return true;
        }
        if start.elapsed() >= max {
            println!("{what}: not reachable after {} s.", max.as_secs());
            return false;
        }
        if !announced {
            println!(
                "{what}: not reachable yet, waiting up to {} s.",
                max.as_secs()
            );
            announced = true;
        }
        tokio::time::sleep(every).await;
    }
}

/// Whether the host of at least one of `urls` resolves and accepts a connection (nothing is requested).
pub async fn any_host_reachable(urls: &[String]) -> bool {
    for url in urls {
        let Ok(url) = reqwest::Url::parse(url) else {
            continue;
        };
        let (Some(host), Some(port)) = (url.host_str(), url.port_or_known_default()) else {
            continue;
        };
        let connect = tokio::net::TcpStream::connect((host, port));
        if matches!(
            tokio::time::timeout(Duration::from_secs(3), connect).await,
            Ok(Ok(_))
        ) {
            return true;
        }
    }
    false
}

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

    #[tokio::test]
    async fn waits_until_ready_or_gives_up() {
        let calls = std::cell::Cell::new(0);
        let tick = Duration::from_millis(1);
        let third = async || {
            calls.set(calls.get() + 1);
            calls.get() == 3
        };
        assert!(wait_until("x", Duration::from_secs(5), tick, third).await);
        assert_eq!(calls.get(), 3);
        assert!(!wait_until("x", Duration::from_millis(5), tick, async || false).await);
    }

    #[tokio::test]
    async fn one_reachable_host_is_enough() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let up = format!("http://{}/feed", server.local_addr().unwrap());
        let bad = "http://127.0.0.1:1/".to_string();
        assert!(any_host_reachable(&[bad.clone(), up]).await);
        assert!(!any_host_reachable(&[bad, "not a url".into()]).await);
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
