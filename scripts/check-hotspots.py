#!/usr/bin/env python3
"""Enforce per-file line-count complexity budget (<= 600 lines; warn at 501-600)."""

from __future__ import annotations

import pathlib
import sys

HARD_LIMIT = 600
WARN_LIMIT = 500

SOURCE_EXTS = {
    ".rs",
    ".js",
    ".jsx",
    ".ts",
    ".tsx",
    ".css",
    ".html",
    ".py",
    ".sh",
}

SKIP_DIRS = {
    ".git",
    ".venv",
    "target",
    "node_modules",
    "dist",
    ".vite",
    "__pycache__",
}


def is_checked_file(path: pathlib.Path, repo_root: pathlib.Path) -> bool:
    rel_parts = path.relative_to(repo_root).parts
    if any(part in SKIP_DIRS for part in rel_parts):
        return False
    if path.suffix in SOURCE_EXTS:
        return True
    if rel_parts and rel_parts[0] == "mise-tasks" and path.is_file():
        return True
    return False


def count_lines(path: pathlib.Path) -> int:
    with path.open("rb") as handle:
        return sum(1 for _ in handle)


def audit(repo_root: pathlib.Path) -> tuple[list[tuple[str, int]], list[tuple[str, int]]]:
    warnings: list[tuple[str, int]] = []
    violations: list[tuple[str, int]] = []
    for path in sorted(repo_root.rglob("*")):
        if not path.is_file() or not is_checked_file(path, repo_root):
            continue
        lines = count_lines(path)
        rel = path.relative_to(repo_root).as_posix()
        if lines > HARD_LIMIT:
            violations.append((rel, lines))
        elif lines > WARN_LIMIT:
            warnings.append((rel, lines))
    return warnings, violations


def self_test() -> int:
    import tempfile

    with tempfile.TemporaryDirectory() as tmp:
        root = pathlib.Path(tmp)
        (root / "ok.rs").write_text("fn ok() {}\n" * 500, encoding="utf-8")
        (root / "warn.rs").write_text("fn warn() {}\n" * 501, encoding="utf-8")
        (root / "bad.rs").write_text("fn bad() {}\n" * 601, encoding="utf-8")
        (root / "target").mkdir()
        (root / "target" / "ignored.rs").write_text("x\n" * 900, encoding="utf-8")

        warnings, violations = audit(root)
        assert warnings == [("warn.rs", 501)], f"unexpected warnings: {warnings}"
        assert violations == [("bad.rs", 601)], f"unexpected violations: {violations}"
    print("check-hotspots.py self-test passed.")
    return 0


def main(argv: list[str]) -> int:
    if "--self-test" in argv:
        return self_test()

    repo_root = pathlib.Path(__file__).resolve().parent.parent
    warnings, violations = audit(repo_root)

    for rel, lines in warnings:
        print(f"WARNING: {rel} has {lines} lines (advisory threshold: > {WARN_LIMIT}, hard limit: {HARD_LIMIT})")

    if violations:
        print(f"\nERROR: {len(violations)} file(s) exceed the {HARD_LIMIT}-line complexity budget:", file=sys.stderr)
        for rel, lines in violations:
            print(f"  {rel}: {lines} lines", file=sys.stderr)
        return 1

    print(f"Hotspot audit clean (<= {HARD_LIMIT} lines per source file, {len(warnings)} advisory warning(s)).")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
