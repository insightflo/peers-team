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
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
MANIFEST_PATH = REPO_ROOT / "web" / "src" / "manifest.json"
PART_EXTENSIONS = (".css", ".html", ".js")


def fail(message: str) -> int:
    print(f"[build_team_html] ERROR: {message}", file=sys.stderr)
    return 1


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
    for part in manifest["parts"]:
        path = REPO_ROOT / part
        if not path.is_file():
            fail(f"part file listed in manifest is missing: {part}")
            return None
        parts.append(path.read_bytes())
    return b"".join(parts)


def check_orphans(manifest: dict) -> list[str]:
    listed = {os.path.normpath(p) for p in manifest["parts"]}
    src_root = REPO_ROOT / "web" / "src"
    orphans = sorted(
        os.path.normpath(str(path.relative_to(REPO_ROOT)))
        for path in src_root.rglob("*")
        if path.is_file()
        and path.suffix in PART_EXTENSIONS
        and os.path.normpath(str(path.relative_to(REPO_ROOT))) not in listed
    )
    return orphans


def write_atomic(output_path: Path, data: bytes) -> None:
    output_path.parent.mkdir(parents=True, exist_ok=True)
    tmp_path = output_path.with_name(output_path.name + ".tmp")
    tmp_path.write_bytes(data)
    os.replace(tmp_path, output_path)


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

    output_path = REPO_ROOT / manifest["output"]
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
