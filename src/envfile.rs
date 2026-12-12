//! Minimal `env.local` loader (ADR 020).
//!
//! Secrets live in `<root>/env.local` (git-ignored) or in the process environment, never in
//! `config/`. Variables already present in the environment win, so a systemd `EnvironmentFile=`
//! or a shell export overrides the file.

use anyhow::{Context, Result};
use std::path::Path;

/// File read at startup, relative to the repo root.
pub const FILE: &str = "env.local";

/// Loads `root/env.local` when it exists. Missing file is not an error.
pub fn load(root: &Path) -> Result<()> {
    let path = root.join(FILE);
    if !path.is_file() {
        return Ok(());
    }
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("cannot read {}", path.display()))?;
    apply(&text);
    Ok(())
}

/// Applies `KEY=VALUE` lines. Blank lines and `#` comments are ignored; quotes are stripped.
fn apply(text: &str) {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
            .unwrap_or(value);
        if key.is_empty() || std::env::var_os(key).is_some() {
            continue;
        }
        // SAFETY: single-threaded at startup, before any runtime threads read the environment.
        unsafe { std::env::set_var(key, value) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_existing_values_and_strips_quotes() {
        // Unique names so the test does not depend on the real environment.
        let a = "NEWSROOM_TEST_ENV_A";
        let b = "NEWSROOM_TEST_ENV_B";
        let c = "NEWSROOM_TEST_ENV_C";
        unsafe { std::env::remove_var(a) };
        unsafe { std::env::set_var(b, "from-process") };

        apply(&format!(
            "# comment\n{a}=plain\n{b}=from-file\n{c} = \"quoted\"\nbroken line\n"
        ));

        assert_eq!(std::env::var(a).unwrap(), "plain");
        assert_eq!(std::env::var(b).unwrap(), "from-process");
        assert_eq!(std::env::var(c).unwrap(), "quoted");
        unsafe {
            std::env::remove_var(a);
            std::env::remove_var(b);
            std::env::remove_var(c);
        }
    }

    #[test]
    fn missing_file_is_ok() {
        load(Path::new("/nonexistent-newsroom")).unwrap();
    }
}
