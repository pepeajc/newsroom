#!/usr/bin/env python3
"""Documentation drift checks (dev tool, stdlib only). Run by scripts/check.sh and the pre-push hook.

Checks, all against the repo as it is now:
  1. every relative Markdown link resolves;
  2. every document under docs/ (except archive/) is linked from docs/README.md;
  3. ADRs are numbered 000..N without gaps or duplicates;
  4. every `cargo run -- <cmd>` / `newsroom <cmd>` in README.md and AGENTS.md names a real subcommand,
     and `kb`/`config` subcommands name a real second level.

Exit code 1 on any problem, so it can gate a commit.
"""
from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DOCS = ROOT / "docs"
INDEX = DOCS / "README.md"
CHECKED = [ROOT / "README.md", ROOT / "AGENTS.md", *DOCS.rglob("*.md")]

LINK = re.compile(r"\[[^\]]*\]\(([^)\s]+)\)")
RUN = re.compile(r"(?:cargo run --|target/[a-z]+/newsroom)\s+([a-z][a-z-]*)(?:\s+([a-z][a-z-]*))?")


def read(path: Path) -> str:
    try:
        return path.read_text(encoding="utf-8")
    except OSError as e:  # pragma: no cover - broken checkout
        print(f"doc-check: cannot read {path}: {e}", file=sys.stderr)
        return ""


def enum_variants(block: str) -> list[str]:
    """`enum Command { Run { .. }, Serve { .. } }` -> ["run", "serve"]."""
    return [
        re.sub(r"(?<!^)(?=[A-Z])", "-", name).lower()
        for name in re.findall(r"^\s{4}([A-Z][A-Za-z]*)\s*(?:,|\{)", block, re.MULTILINE)
    ]


def enum_block(source: str, name: str) -> str:
    start = source.find(f"enum {name} {{")
    if start < 0:
        return ""
    depth, i = 0, source.index("{", start)
    for j in range(i, len(source)):
        if source[j] == "{":
            depth += 1
        elif source[j] == "}":
            depth -= 1
            if depth == 0:
                return source[i : j + 1]
    return ""


def main() -> int:
    problems: list[str] = []

    # 1. relative links
    for md in CHECKED:
        text = read(md)
        for raw in LINK.findall(text):
            if raw.startswith(("http://", "https://", "mailto:", "#")):
                continue
            target = raw.split("#", 1)[0]
            if target and not (md.parent / target).resolve().exists():
                problems.append(f"{md.relative_to(ROOT)}: broken link -> {raw}")

    # 2. index coverage
    index_text = read(INDEX)
    for md in sorted(DOCS.rglob("*.md")):
        rel = md.relative_to(DOCS)
        if md == INDEX or "archive" in rel.parts:
            continue
        if rel.as_posix() not in index_text:
            problems.append(f"docs/{rel}: not linked from docs/README.md")

    # 3. ADR numbering
    numbers = sorted(
        int(p.name[:3]) for p in (DOCS / "decisions").glob("*.md") if p.name[:3].isdigit()
    )
    if numbers:
        missing = sorted(set(range(numbers[0], numbers[-1] + 1)) - set(numbers))
        if missing:
            problems.append(f"docs/decisions: missing ADR number(s) {missing}")
        if len(numbers) != len(set(numbers)):
            problems.append("docs/decisions: duplicated ADR number")

    # 4. subcommands used in the docs
    source = read(ROOT / "src" / "main.rs")
    commands = set(enum_variants(enum_block(source, "Command")))
    nested = {
        "kb": set(enum_variants(enum_block(source, "KbCommand"))),
        "config": set(enum_variants(enum_block(source, "ConfigCommand"))),
    }
    if not commands:
        problems.append("doc-check: cannot find `enum Command` in src/main.rs")
    for md in (ROOT / "README.md", ROOT / "AGENTS.md"):
        for first, second in RUN.findall(read(md)):
            if first not in commands:
                problems.append(f"{md.name}: unknown subcommand `{first}`")
            elif first in nested and second and second not in nested[first]:
                problems.append(f"{md.name}: unknown subcommand `{first} {second}`")

    if problems:
        print("doc-check: problems found", file=sys.stderr)
        for p in problems:
            print(f"  - {p}", file=sys.stderr)
        return 1
    print(f"doc-check: OK ({len(CHECKED)} files, ADRs 0-{numbers[-1] if numbers else 0})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
