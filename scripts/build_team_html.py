#!/usr/bin/env python3
"""Assemble web/team.html from the web/src/ part tree (MOD-01).

Reads web/src/manifest.json ({"output": ..., "parts": [...]}) and concatenates
the parts in the exact listed order as raw UTF-8 bytes, without altering line
endings, so the assembled output is byte-for-byte identical to the canonical
monolithic file.

Modes:
  default / --write  Atomically write the assembled output (temp file +
                     os.replace) and print its SHA-256 and line count.
  --check            Compare the assembled bytes against the existing output
                     file. Exits 0 with OK when identical; exits 1 with an
                     actionable message when drifted.

Also validates that every part listed in the manifest exists and that no
orphan .css/.html/.js file sits under web/src/ unlisted in the manifest.

Python 3 stdlib only.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
import sys
import tempfile
from pathlib import Path, PureWindowsPath

REPO_ROOT = Path(__file__).resolve().parent.parent
MANIFEST_PATH = REPO_ROOT / "web" / "src" / "manifest.json"
PART_EXTENSIONS = (".css", ".html", ".js")


def fail(message: str) -> int:
    print(f"[build_team_html] ERROR: {message}", file=sys.stderr)
    return 1


def resolve_confined_path(rel_str: str, base_dir: Path, label: str) -> Path | None:
    if not isinstance(rel_str, str) or not rel_str:
        fail(f"{label} must be a non-empty relative path string")
        return None

    rel_path = Path(rel_str)
    if (
        rel_str.startswith("/")
        or rel_path.is_absolute()
        or "\\" in rel_str
        or PureWindowsPath(rel_str).drive
    ):
        fail(f"{label} must not be absolute or use Windows drive/backslash syntax: {rel_str!r}")
        return None

    segments = rel_str.split("/")
    if any(segment in (".", "..") for segment in segments) or any(
        part in (".", "..") for part in rel_path.parts
    ):
        fail(f"{label} must not contain '.' or '..' path segments: {rel_str!r}")
        return None

    candidate = REPO_ROOT / rel_str
    if candidate.is_symlink():
        fail(f"{label} must not be a symlink: {rel_str}")
        return None

    current = candidate.parent
    while current != REPO_ROOT and current.is_relative_to(REPO_ROOT):
        if current.is_symlink():
            fail(f"{label} has a symlinked parent directory: {current}")
            return None
        current = current.parent

    try:
        resolved_base = base_dir.resolve()
        resolved_target = candidate.resolve(strict=False)
    except (OSError, RuntimeError) as exc:
        fail(f"{label} cannot be resolved safely: {exc}")
        return None

    if not resolved_target.is_relative_to(resolved_base) or resolved_target == resolved_base:
        fail(f"{label} escapes its allowed directory: {rel_str}")
        return None
    return candidate


def load_manifest() -> dict | None:
    try:
        raw = MANIFEST_PATH.read_text(encoding="utf-8")
    except FileNotFoundError:
        fail(f"manifest not found: {MANIFEST_PATH}")
        return None
    try:
        manifest = json.loads(raw)
    except json.JSONDecodeError as exc:
        fail(f"manifest is not valid JSON: {exc}")
        return None
    if not isinstance(manifest, dict) or not isinstance(manifest.get("parts"), list):
        fail("manifest must be an object with a 'parts' array")
        return None
    if not manifest.get("output"):
        fail("manifest is missing the 'output' field")
        return None
    for part in manifest["parts"]:
        if not isinstance(part, str) or not part.startswith("web/src/"):
            fail(f"manifest part entries must be web/src/ paths, got: {part!r}")
            return None
    return manifest


def assemble(manifest: dict) -> bytes | None:
    parts: list[bytes] = []
    src_root = REPO_ROOT / "web" / "src"
    for part in manifest["parts"]:
        path = resolve_confined_path(part, src_root, "manifest part")
        if path is None:
            return None
        if path.is_symlink():
            fail(f"part file listed in manifest must not be a symlink: {part}")
            return None
        if not path.is_file():
            fail(f"part file listed in manifest is missing: {part}")
            return None
        parts.append(path.read_bytes())
    return b"".join(parts)


def check_orphans(manifest: dict) -> list[str]:
    listed = {os.path.normpath(p) for p in manifest["parts"]}
    src_root = REPO_ROOT / "web" / "src"
    findings: list[str] = []

    def rel(path: Path) -> str:
        return os.path.normpath(str(path.relative_to(REPO_ROOT)))

    if src_root.is_symlink():
        return [f"{rel(src_root)} (symlink)"]

    for root, dirnames, filenames in os.walk(src_root, followlinks=False):
        root_path = Path(root)
        for name in dirnames:
            path = root_path / name
            if path.is_symlink():
                findings.append(f"{rel(path)} (symlink)")
        for name in filenames:
            path = root_path / name
            rel_path = rel(path)
            if path.is_symlink():
                findings.append(f"{rel_path} (symlink)")
            elif path.is_file() and path.suffix in PART_EXTENSIONS and rel_path not in listed:
                findings.append(rel_path)
    return sorted(findings)


def write_atomic(output_path: Path, data: bytes) -> None:
    output_path.parent.mkdir(parents=True, exist_ok=True)
    tmp_path: Path | None = None
    replaced = False
    try:
        with tempfile.NamedTemporaryFile(
            dir=output_path.parent,
            prefix=f".{output_path.name}.",
            suffix=".tmp",
            delete=False,
        ) as tf:
            tmp_path = Path(tf.name)
            tf.write(data)
            tf.flush()
            os.fsync(tf.fileno())
        os.replace(tmp_path, output_path)
        replaced = True
    finally:
        if not replaced and tmp_path is not None:
            tmp_path.unlink(missing_ok=True)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Assemble web/team.html from web/src/ parts (MOD-01)."
    )
    parser.add_argument(
        "--write",
        action="store_true",
        help="write the assembled output (default when no mode flag is given)",
    )
    parser.add_argument(
        "--check",
        action="store_true",
        help="compare assembled bytes against the existing output file",
    )
    args = parser.parse_args(argv)

    manifest = load_manifest()
    if manifest is None:
        return 1

    orphans = check_orphans(manifest)
    if orphans:
        fail(
            "orphan part file(s) under web/src/ not listed in manifest.json: "
            + ", ".join(orphans)
        )
        return 1

    data = assemble(manifest)
    if data is None:
        return 1

    output_path = resolve_confined_path(manifest["output"], REPO_ROOT, "manifest output")
    if output_path is None:
        return 1
    try:
        resolved_root = REPO_ROOT.resolve()
        resolved_output_parent = output_path.parent.resolve(strict=False)
    except (OSError, RuntimeError) as exc:
        fail(f"manifest output parent cannot be resolved safely: {exc}")
        return 1
    if not resolved_output_parent.is_relative_to(resolved_root):
        fail(f"manifest output parent escapes its allowed directory: {manifest['output']}")
        return 1

    digest = hashlib.sha256(data).hexdigest()
    line_count = data.count(b"\n")

    if args.check and not args.write:
        try:
            current = output_path.read_bytes()
        except FileNotFoundError:
            fail(
                f"output file does not exist: {manifest['output']} — "
                "Run: python3 scripts/build_team_html.py"
            )
            return 1
        if current == data:
            print(
                f"OK: {manifest['output']} is byte-for-byte identical to the "
                f"{len(manifest['parts'])} parts in web/src/manifest.json "
                f"(sha256={digest}, lines={line_count})"
            )
            return 0
        fail(
            f"{manifest['output']} has drifted from web/src/ parts "
            f"(existing sha256={hashlib.sha256(current).hexdigest()}, "
            f"assembled sha256={digest}). "
            "Run: python3 scripts/build_team_html.py"
        )
        return 1

    write_atomic(output_path, data)
    print(
        f"assembled {manifest['output']} from {len(manifest['parts'])} parts: "
        f"sha256={digest}, lines={line_count}"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
