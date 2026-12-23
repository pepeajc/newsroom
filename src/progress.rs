//! Pipeline progress tracking for the dashboard.
//! Writes incremental progress to a JSON file that the serve module reads.

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

/// Global flag to track if a pipeline is running.
static PIPELINE_RUNNING: AtomicBool = AtomicBool::new(false);

/// Progress file name in the data directory.
const PROGRESS_FILE: &str = "pipeline-progress.json";

/// Stage names in order.
const STAGES: &[&str] = &[
    "fetch", "evaluate", "facts", "write", "verify", "videos", "publish", "rosters",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PipelineProgress {
    pub running: bool,
    pub started_at: String,
    pub current_area: String,
    pub current_stage: String,
    pub stage_status: StageStatus,
    pub elapsed_seconds: f64,
    pub completed_stages: Vec<String>,
    pub total_stages: usize,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum StageStatus {
    Running,
    Pending,
    Completed,
    Failed,
    Skipped,
}

impl Default for PipelineProgress {
    fn default() -> Self {
        Self {
            running: false,
            started_at: String::new(),
            current_area: String::new(),
            current_stage: String::new(),
            stage_status: StageStatus::Pending,
            elapsed_seconds: 0.0,
            completed_stages: Vec::new(),
            total_stages: STAGES.len(),
        }
    }
}

/// Start tracking a pipeline run.
pub fn start(area: &str) {
    PIPELINE_RUNNING.store(true, Ordering::SeqCst);
    let progress = PipelineProgress {
        running: true,
        started_at: jiff::ZonedDateTime::now().to_string(),
        current_area: area.to_string(),
        current_stage: String::new(),
        stage_status: StageStatus::Pending,
        elapsed_seconds: 0.0,
        completed_stages: Vec::new(),
        total_stages: STAGES.len(),
    };
    let _ = write_progress(&progress);
}

/// Update progress to a new stage.
pub fn update_stage(area: &str, stage: &str, status: StageStatus) {
    let mut progress = read_progress().unwrap_or_default();
    progress.running = PIPELINE_RUNNING.load(Ordering::SeqCst);
    progress.current_area = area.to_string();
    progress.current_stage = stage.to_string();
    progress.stage_status = status;

    match status {
        StageStatus::Running => {
            // Stage just started
        }
        StageStatus::Completed | StageStatus::Failed | StageStatus::Skipped => {
            if !progress.completed_stages.contains(&stage.to_string()) {
                progress.completed_stages.push(stage.to_string());
            }
        }
        StageStatus::Pending => {}
    }

    let _ = write_progress(&progress);
}

/// Mark the pipeline as finished.
pub fn finish() {
    PIPELINE_RUNNING.store(false, Ordering::SeqCst);
    let mut progress = read_progress().unwrap_or_default();
    progress.running = false;
    progress.stage_status = StageStatus::Completed;
    let _ = write_progress(&progress);
}

/// Read the current progress from the file.
pub fn read_progress() -> Option<PipelineProgress> {
    let path = progress_path()?;
    let content = std::fs::read_to_string(&path).ok()?;
    serde_json::from_str(&content).ok()
}

/// Write progress to the file.
fn write_progress(progress: &PipelineProgress) -> Result<()> {
    let Some(path) = progress_path() else {
        return Ok(());
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let json = serde_json::to_string_pretty(progress)?;
    std::fs::write(path, json)?;
    Ok(())
}

/// Get the path to the progress file.
fn progress_path() -> Option<PathBuf> {
    // Use the current working directory's data folder
    std::env::current_dir()
        .ok()
        .map(|d| d.join("data").join(PROGRESS_FILE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_serialization() {
        let progress = PipelineProgress {
            running: true,
            started_at: "2026-12-16T10:00:00Z".to_string(),
            current_area: "nba".to_string(),
            current_stage: "evaluate".to_string(),
            stage_status: StageStatus::Running,
            elapsed_seconds: 45.5,
            completed_stages: vec!["fetch".to_string()],
            total_stages: 8,
        };
        let json = serde_json::to_string(&progress).unwrap();
        let decoded: PipelineProgress = serde_json::from_str(&json).unwrap();
        assert!(decoded.running);
        assert_eq!(decoded.current_stage, "evaluate");
    }
}
