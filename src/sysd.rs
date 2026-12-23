//! Thin wrapper over `systemctl --user` for the dashboard (ADR 021): read the state of the daily
//! timer/service and run a fixed set of actions. Nothing here takes user-supplied arguments.

use anyhow::{Context, Result, bail};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const TIMER: &str = "newsroom.timer";
pub const SERVICE: &str = "newsroom.service";
/// Weekly KB backup timer/service (ADR 023), shown read-only in the dashboard.
pub const BACKUP_TIMER: &str = "newsroom-kb-backup.timer";
pub const BACKUP_SERVICE: &str = "newsroom-kb-backup.service";
/// Daily digest email (ADR 028): installed and enabled together with the daily run.
pub const DELIVER_TIMER: &str = "newsroom-deliver.timer";
pub const DELIVER_SERVICE: &str = "newsroom-deliver.service";
/// Where the unit templates live (repo-relative) and the literal repo path they contain.
const TEMPLATE_DIR: &str = "deploy/systemd";
const TEMPLATE_ROOT: &str = "%h/Escritorio/Proyectos/editoralMultiAgent";
const TIMER_PROPS: &[&str] = &[
    "LoadState",
    "ActiveState",
    "UnitFileState",
    "TimersCalendar",
    "NextElapseUSecRealtime",
    "LastTriggerUSec",
];
const SERVICE_PROPS: &[&str] = &[
    "LoadState",
    "ActiveState",
    "Result",
    "ExecMainStatus",
    "ExecMainStartTimestamp",
    "ExecMainExitTimestamp",
];

/// The fixed set of things the dashboard may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Write the unit files (with this repo's path) to `~/.config/systemd/user` and reload.
    Install,
    /// `enable --now` the timer.
    Enable,
    /// `disable --now` the timer.
    Disable,
    /// Start a full run now.
    RunNow,
    /// Stop a run in progress.
    Stop,
}

impl Action {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "install" => Self::Install,
            "enable" => Self::Enable,
            "disable" => Self::Disable,
            "run-now" => Self::RunNow,
            "stop" => Self::Stop,
            _ => return None,
        })
    }
}

#[derive(Debug, Serialize, Default, PartialEq, Eq)]
pub struct TimerStatus {
    pub installed: bool,
    pub enabled: bool,
    pub active: bool,
    /// systemd's own `OnCalendar` text, e.g. `*-*-* 07:30:00 Europe/Madrid`.
    pub calendar: String,
    pub next_run: String,
    pub last_trigger: String,
}

#[derive(Debug, Serialize, Default, PartialEq, Eq)]
pub struct ServiceStatus {
    pub installed: bool,
    /// `inactive` | `active` | `activating` | `failed` …
    pub state: String,
    /// `success` | `exit-code` | `timeout` …
    pub result: String,
    pub exit_status: String,
    pub started: String,
    pub finished: String,
}

#[derive(Debug, Serialize, Default)]
pub struct Status {
    pub available: bool,
    pub timer: TimerStatus,
    pub service: ServiceStatus,
    /// Weekly KB backup timer/service (ADR 023); defaults to empty/not installed if not present.
    pub backup_timer: TimerStatus,
    pub backup_service: ServiceStatus,
    /// Daily digest timer/service (ADR 028).
    pub deliver_timer: TimerStatus,
    pub deliver_service: ServiceStatus,
    /// `loginctl enable-linger`: runs without an open session.
    pub linger: Option<bool>,
}

/// Parses `systemctl show` output (`Key=Value` per line).
/// A key systemd repeats (one `TimersCalendar` line per `OnCalendar`) keeps every value, one per line.
pub fn parse_show(text: &str) -> HashMap<String, String> {
    let mut map: HashMap<String, String> = HashMap::new();
    for (k, v) in text.lines().filter_map(|l| l.split_once('=')) {
        map.entry(k.trim().to_string())
            .and_modify(|old| {
                old.push('\n');
                old.push_str(v.trim());
            })
            .or_insert_with(|| v.trim().to_string());
    }
    map
}

/// `{ OnCalendar=*-*-* 07:30:00 Europe/Madrid ; next_elapse=… }` → `*-*-* 07:30:00 Europe/Madrid`; several
/// calendars (one per line) are sorted and joined with `, `.
pub fn calendar_of(timers_calendar: &str) -> String {
    let mut all: Vec<String> = timers_calendar
        .lines()
        .filter_map(|l| l.split_once("OnCalendar="))
        .map(|(_, rest)| rest.split(" ;").next().unwrap_or(rest).trim().to_string())
        .collect();
    all.sort();
    all.join(", ")
}

pub fn timer_from(props: &HashMap<String, String>) -> TimerStatus {
    let get = |k: &str| props.get(k).cloned().unwrap_or_default();
    let installed = get("LoadState") == "loaded";
    TimerStatus {
        installed,
        enabled: get("UnitFileState") == "enabled",
        active: get("ActiveState") == "active",
        calendar: calendar_of(&get("TimersCalendar")),
        next_run: get("NextElapseUSecRealtime"),
        last_trigger: get("LastTriggerUSec"),
    }
}

pub fn service_from(props: &HashMap<String, String>) -> ServiceStatus {
    let get = |k: &str| props.get(k).cloned().unwrap_or_default();
    ServiceStatus {
        installed: get("LoadState") == "loaded",
        state: get("ActiveState"),
        result: get("Result"),
        exit_status: get("ExecMainStatus"),
        started: get("ExecMainStartTimestamp"),
        finished: get("ExecMainExitTimestamp"),
    }
}

fn systemctl(args: &[&str]) -> Result<String> {
    let out = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .output()
        .context("cannot run systemctl")?;
    if !out.status.success() {
        bail!(
            "systemctl --user {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `systemctl show` succeeds even for unknown units (LoadState=not-found).
fn show(unit: &str, props: &[&str]) -> Result<HashMap<String, String>> {
    let mut args = vec!["show", unit];
    let flags: Vec<String> = props.iter().map(|p| format!("--property={p}")).collect();
    args.extend(flags.iter().map(String::as_str));
    Ok(parse_show(&systemctl(&args)?))
}

pub fn status() -> Status {
    let timer = show(TIMER, TIMER_PROPS);
    let service = show(SERVICE, SERVICE_PROPS);
    let backup_timer = show(BACKUP_TIMER, TIMER_PROPS);
    let backup_service = show(BACKUP_SERVICE, SERVICE_PROPS);
    let deliver_timer = show(DELIVER_TIMER, TIMER_PROPS);
    let deliver_service = show(DELIVER_SERVICE, SERVICE_PROPS);
    let (Ok(timer), Ok(service)) = (timer, service) else {
        return Status::default();
    };
    Status {
        available: true,
        timer: timer_from(&timer),
        service: service_from(&service),
        backup_timer: backup_timer.as_ref().map(timer_from).unwrap_or_default(),
        backup_service: backup_service
            .as_ref()
            .map(service_from)
            .unwrap_or_default(),
        deliver_timer: deliver_timer.as_ref().map(timer_from).unwrap_or_default(),
        deliver_service: deliver_service
            .as_ref()
            .map(service_from)
            .unwrap_or_default(),
        linger: linger(),
    }
}

fn linger() -> Option<bool> {
    let user = std::env::var("USER").ok()?;
    let out = Command::new("loginctl")
        .args(["show-user", &user, "--property=Linger"])
        .output()
        .ok()?;
    let props = parse_show(&String::from_utf8_lossy(&out.stdout));
    Some(props.get("Linger").is_some_and(|v| v == "yes"))
}

/// Last lines of the service's journal.
pub fn log_tail(lines: usize) -> Vec<String> {
    let n = lines.to_string();
    Command::new("journalctl")
        .args(["--user", "-u", SERVICE, "-n", &n, "-o", "cat", "--no-pager"])
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// A unit template with this repo's absolute path in place of the author's.
pub fn render_unit(template: &str, root: &Path) -> String {
    template.replace(TEMPLATE_ROOT, &root.to_string_lossy())
}

fn unit_dir() -> Result<PathBuf> {
    let home = std::env::var("HOME").context("HOME is not set")?;
    Ok(PathBuf::from(home).join(".config/systemd/user"))
}

fn install(root: &Path) -> Result<String> {
    let root = root
        .canonicalize()
        .context("cannot resolve the repo root")?;
    let binary = root.join("target/release/newsroom");
    if !binary.exists() {
        bail!(
            "{} does not exist: run `cargo build --release` first",
            binary.display()
        );
    }
    let dir = unit_dir()?;
    std::fs::create_dir_all(&dir)?;
    for name in [SERVICE, TIMER, DELIVER_SERVICE, DELIVER_TIMER] {
        let src = root.join(TEMPLATE_DIR).join(name);
        let text = std::fs::read_to_string(&src)
            .with_context(|| format!("cannot read {}", src.display()))?;
        std::fs::write(dir.join(name), render_unit(&text, &root))?;
    }
    systemctl(&["daemon-reload"])?;
    Ok(format!("Units written to {}", dir.display()))
}

/// Runs one dashboard action; returns a short human message.
pub fn apply(action: Action, root: &Path) -> Result<String> {
    match action {
        Action::Install => install(root),
        Action::Enable => {
            systemctl(&["enable", "--now", TIMER])?;
            // The digest timer is optional (units written by an older install may lack it).
            let digest = systemctl(&["enable", "--now", DELIVER_TIMER]).is_ok();
            Ok(format!(
                "Timer enabled{}",
                if digest { " (digest timer too)" } else { "" }
            ))
        }
        Action::Disable => {
            systemctl(&["disable", "--now", TIMER])?;
            let _ = systemctl(&["disable", "--now", DELIVER_TIMER]);
            Ok("Timer disabled".into())
        }
        Action::RunNow => {
            systemctl(&["start", "--no-block", SERVICE])?;
            Ok("Run started".into())
        }
        Action::Stop => {
            systemctl(&["stop", SERVICE])?;
            Ok("Run stopped".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn show_output_is_parsed() {
        let p = parse_show(
            "LoadState=loaded\nActiveState=active\nTimersCalendar={ OnCalendar=*-*-* 07:30:00 Europe/Madrid ; next_elapse=Sun 2026-12-13 07:30:00 CET }\nEmpty=\n",
        );
        assert_eq!(p["LoadState"], "loaded");
        assert_eq!(p["Empty"], "");
        assert_eq!(
            calendar_of(&p["TimersCalendar"]),
            "*-*-* 07:30:00 Europe/Madrid"
        );
        assert_eq!(calendar_of(""), "");
        let two = parse_show(
            "TimersCalendar={ OnCalendar=*-*-* 11:30:00 Europe/Madrid ; next_elapse=x }\n\
             TimersCalendar={ OnCalendar=*-*-* 09:00:00 Europe/Madrid ; next_elapse=y }\n",
        );
        assert_eq!(
            calendar_of(&two["TimersCalendar"]),
            "*-*-* 09:00:00 Europe/Madrid, *-*-* 11:30:00 Europe/Madrid"
        );
    }

    #[test]
    fn timer_and_service_states_are_derived() {
        let t = timer_from(&parse_show(
            "LoadState=loaded\nActiveState=active\nUnitFileState=enabled\nNextElapseUSecRealtime=Sun 2026-12-13 07:30:00 CET\n",
        ));
        assert!(t.installed && t.enabled && t.active);
        assert_eq!(t.next_run, "Sun 2026-12-13 07:30:00 CET");
        let missing = timer_from(&parse_show("LoadState=not-found\nActiveState=inactive\n"));
        assert!(!missing.installed && !missing.enabled && !missing.active);
        let s = service_from(&parse_show(
            "LoadState=loaded\nActiveState=failed\nResult=exit-code\nExecMainStatus=1\n",
        ));
        assert!(s.installed);
        assert_eq!(
            (s.state.as_str(), s.result.as_str()),
            ("failed", "exit-code")
        );
    }

    #[test]
    fn unit_template_gets_this_repo_path() {
        let text = format!(
            "WorkingDirectory={TEMPLATE_ROOT}\nExecStart={TEMPLATE_ROOT}/target/release/newsroom run\n"
        );
        let out = render_unit(&text, Path::new("/srv/news"));
        assert!(out.contains("WorkingDirectory=/srv/news\n"));
        assert!(out.contains("ExecStart=/srv/news/target/release/newsroom run"));
        assert!(!out.contains("%h"));
    }

    #[test]
    fn status_serializes_backup_units_as_well() {
        let v = serde_json::to_value(Status::default()).unwrap();
        for key in ["timer", "service", "backup_timer", "backup_service"] {
            assert!(v.get(key).is_some(), "missing {key}");
        }
    }

    #[test]
    fn backup_timer_calendar_is_parsed_like_the_daily_one() {
        let t = timer_from(&parse_show(
            "LoadState=loaded\nActiveState=active\nUnitFileState=enabled\n\
             TimersCalendar={ OnCalendar=Sun *-*-* 09:00:00 Europe/Madrid ; next_elapse=Sun 2026-12-20 09:00:00 CET }\n",
        ));
        assert!(t.installed && t.enabled && t.active);
        assert_eq!(t.calendar, "Sun *-*-* 09:00:00 Europe/Madrid");
    }

    #[test]
    fn only_known_actions_parse() {
        assert_eq!(Action::parse("run-now"), Some(Action::RunNow));
        assert_eq!(Action::parse("install"), Some(Action::Install));
        assert_eq!(Action::parse("rm -rf /"), None);
    }

    #[test]
    fn shipped_templates_contain_the_substituted_path() {
        let text = std::fs::read_to_string(Path::new(TEMPLATE_DIR).join(SERVICE)).unwrap();
        assert!(
            text.contains(TEMPLATE_ROOT),
            "service lost its template path"
        );
    }
}
