//! Writer agents: prompt assembly (persona + skills + glossary + faithfulness rules + fact sheet).
//!
//! Generation itself arrives in Phase 6. See docs/PLAN.md §1 step 8 and §4.E.

use crate::config::{Area, Config, WriterProfile};
use anyhow::{Context, Result};
use std::fs;
use std::path::Path;

/// Mandatory rules appended to every writer prompt; cannot be disabled per profile.
pub const FAITHFULNESS_RULES: &str = "system_prompts/faithfulness_rules.md";

/// Placeholder shown by `write --show-prompt` until fact sheets exist.
pub const FACT_SHEET_PLACEHOLDER: &str = "(fact sheet JSON goes here)";

/// Builds the system prompt for `writer`. `fact_sheet` is the JSON fact sheet (Phase 6).
pub fn assemble_prompt(
    cfg: &Config,
    area: &Area,
    writer: &WriterProfile,
    fact_sheet: Option<&str>,
) -> Result<String> {
    let common = cfg.common_skills_dir();
    let mut out = String::new();

    out.push_str("# Persona\n\n");
    out.push_str(read(&area.resolve_asset(&writer.persona, &common))?.trim());
    out.push_str("\n\n");

    if !writer.skills.is_empty() {
        out.push_str("# Style skills\n\n");
        for rel in &writer.skills {
            out.push_str(read(&area.resolve_asset(rel, &common))?.trim());
            out.push_str("\n\n");
        }
    }

    if !area.glossary.terms.is_empty() {
        out.push_str("# Terminology\n\nWhen these terms appear, use the given translation:\n");
        for (src, dst) in &area.glossary.terms {
            out.push_str(&format!("- \"{src}\" → \"{dst}\"\n"));
        }
        out.push('\n');
    }

    let [min, max] = writer.word_range;
    out.push_str(&format!(
        "# Task\n\nWrite a news article in {} of {min}–{max} words, based only on the fact sheet below.\n\n",
        language_name(&area.settings.output_language)
    ));

    out.push_str(read(&cfg.root.join(FAITHFULNESS_RULES))?.trim());
    out.push_str("\n\n# FACT SHEET\n\n");
    out.push_str(fact_sheet.unwrap_or(FACT_SHEET_PLACEHOLDER));
    out.push('\n');
    Ok(out)
}

/// Human-readable language name for prompts (models follow names better than codes).
pub fn language_name(code: &str) -> &str {
    match code {
        "es" => "Spanish",
        "en" => "English",
        "fr" => "French",
        "it" => "Italian",
        "pt" => "Portuguese",
        "de" => "German",
        other => other,
    }
}

fn read(path: &Path) -> Result<String> {
    fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn prompt_contains_all_parts_in_order() {
        let cfg = Config::load(&PathBuf::from(env!("CARGO_MANIFEST_DIR"))).unwrap();
        let area = cfg.area("nba").unwrap();
        let writer = area.writer("recap").unwrap();
        let p = assemble_prompt(&cfg, area, writer, Some("{\"facts\":[]}")).unwrap();

        let order = [
            "# Persona",
            "Skill: Game recap structure",
            "Skill: Absolute dates",
            "\"rebound\" → \"rebote\"",
            "in Spanish of 350–600 words",
            "Faithfulness rules",
            "# FACT SHEET",
            "{\"facts\":[]}",
        ];
        let mut pos = 0;
        for needle in order {
            let found = p[pos..]
                .find(needle)
                .unwrap_or_else(|| panic!("'{needle}' missing or out of order"));
            pos += found + needle.len();
        }
    }
}
