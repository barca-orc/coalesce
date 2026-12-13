#!/usr/bin/env python3
"""Extract replay fixture files from barca-orc/coalesce issue bodies (#1–#9)."""

from __future__ import annotations

import json
import re
import subprocess
import sys
from pathlib import Path

REPO = "barca-orc/coalesce"
ISSUES = range(1, 10)
OUT = Path(__file__).resolve().parents[1] / "tests/fixtures/github-issue-replay"

# `cases/foo/bar/baz` or `build-git-repos.sh`
FENCE = re.compile(
    r"`(cases/[^`]+|build-git-repos\.sh)`\s*\n+```(\w*)\n(.*?)```",
    re.S,
)


def issue_body(num: int) -> str:
    out = subprocess.check_output(
        ["gh", "issue", "view", str(num), "--repo", REPO, "--json", "body", "-q", ".body"],
        text=True,
    )
    return out


def extract(body: str) -> dict[str, str]:
    files: dict[str, str] = {}
    for m in FENCE.finditer(body):
        raw = m.group(1)
        if raw == "build-git-repos.sh":
            rel = raw
        elif raw.startswith("cases/"):
            rel = raw.removeprefix("cases/")
        else:
            continue
        files[rel] = m.group(3).rstrip("\n") + "\n"
    return files


def main() -> int:
    merged: dict[str, str] = {}
    for n in ISSUES:
        body = issue_body(n)
        chunk = extract(body)
        if not chunk:
            print(f"warning: issue #{n}: no files extracted", file=sys.stderr)
            continue
        for path, content in chunk.items():
            if path in merged and merged[path] != content:
                print(f"warning: #{n} overwrites {path}", file=sys.stderr)
            merged[path] = content
        print(f"issue #{n}: {len(chunk)} files", file=sys.stderr)

    for rel, content in sorted(merged.items()):
        dest = OUT / rel
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_text(content)
    print(f"wrote {len(merged)} files under {OUT}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())