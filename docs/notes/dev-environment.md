# Development environment

- Machine: Ubuntu 24.04, i7-8750H (6c/12t, AVX2), 31 GB RAM, Quadro P1000 4 GB.
- Rust: installed via rustup for the user only (`~/.cargo`, `~/.rustup`), installed with `--no-modify-path`.
  In a new shell: `. "$HOME/.cargo/env"` (or add that line to `~/.bashrc`).
- Edition 2024. Dependencies are added with `cargo add` (current versions), not pinned by hand.
- clap needs the `env` feature for `#[arg(env = ...)]`.
- Tests read the real `config/` via `CARGO_MANIFEST_DIR` and break temp copies (tempfile) to test validation.
