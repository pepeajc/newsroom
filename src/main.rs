//! `newsroom` CLI entry point. Design: docs/PLAN.md. Current status: docs/STATUS.md.

mod config;
mod writer;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};
use config::Config;
use std::path::PathBuf;
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(
    name = "newsroom",
    version,
    about = "Local multi-agent newsroom (Rust + Ollama)"
)]
struct Cli {
    /// Repo root containing config/, kb/ and system_prompts/.
    #[arg(long, global = true, default_value = ".", env = "NEWSROOM_ROOT")]
    root: PathBuf,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Full pipeline for all active areas (or one).
    Run {
        #[arg(long)]
        area: Option<String>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Fetch RSS/HTML sources.
    Fetch {
        #[arg(long)]
        area: Option<String>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Score and route fetched items with the editor agent.
    Evaluate {
        #[arg(long)]
        area: Option<String>,
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Generate drafts.
    Write {
        #[arg(long)]
        area: Option<String>,
        #[arg(long)]
        writer: Option<String>,
        /// Print the assembled prompt instead of generating (requires --area and --writer).
        #[arg(long)]
        show_prompt: bool,
    },
    /// Verify drafts against their fact sheets.
    Verify {
        #[arg(long)]
        area: Option<String>,
    },
    /// Knowledge base tools.
    Kb {
        #[command(subcommand)]
        command: KbCommand,
    },
    /// Configuration tools.
    Config {
        #[command(subcommand)]
        command: ConfigCommand,
    },
}

#[derive(Subcommand)]
enum KbCommand {
    Validate {
        #[arg(long)]
        area: Option<String>,
    },
    Search {
        text: String,
        #[arg(long)]
        area: Option<String>,
    },
    Import {
        file: PathBuf,
        #[arg(long)]
        area: String,
    },
    Proposals {
        #[arg(long)]
        area: Option<String>,
    },
}

#[derive(Subcommand)]
enum ConfigCommand {
    /// Validate config/ and print a summary.
    Check,
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();
    let cfg = Config::load(&cli.root)?;

    match cli.command {
        Command::Config {
            command: ConfigCommand::Check,
        } => config_check(&cfg),
        Command::Write {
            area: Some(area),
            writer: Some(writer),
            show_prompt: true,
        } => {
            let area = cfg.area(&area)?;
            let writer = area.writer(&writer)?;
            print!("{}", writer::assemble_prompt(&cfg, area, writer, None)?);
            Ok(())
        }
        Command::Write {
            show_prompt: true, ..
        } => bail!("--show-prompt requires --area and --writer"),
        Command::Run { .. } => not_yet(8),
        Command::Fetch { .. } => not_yet(2),
        Command::Evaluate { .. } => not_yet(4),
        Command::Write { .. } => not_yet(6),
        Command::Verify { .. } => not_yet(7),
        Command::Kb { .. } => not_yet(5),
    }
}

fn config_check(cfg: &Config) -> Result<()> {
    println!("Configuration OK ({})", cfg.root.display());
    println!(
        "Models: editor={} facts={} verifier={}",
        cfg.global.models.editor, cfg.global.models.facts, cfg.global.models.verifier
    );
    for area in &cfg.areas {
        let s = &area.settings;
        let active_sources = area.sources.iter().filter(|x| x.active).count();
        println!(
            "- {} ({}){}: {} categories, {} writers [{}], {}/{} sources active",
            s.id,
            s.name,
            if s.active { "" } else { " [inactive]" },
            s.classification.categories.len(),
            area.writers.len(),
            area.writers
                .iter()
                .map(|w| w.id.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            active_sources,
            area.sources.len(),
        );
    }
    Ok(())
}

fn not_yet(phase: u8) -> Result<()> {
    bail!("not implemented yet (planned for Phase {phase}, see docs/PLAN.md §10)")
}
