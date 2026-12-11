#!/usr/bin/env bash
# scripts/worktree-provision.sh — Safe `.worktreeinclude` provisioner for agent-owned worktrees.
#
# Copies untracked files listed in <MAIN_REPO>/.worktreeinclude from the main
# checkout into a git worktree, then (only with --owned) runs the worktree's
# .peers-env-setup.sh hook AFTER the copy phase.
#
# Security invariants (see docs/worktree-hooks.md for the full contract):
#   1. Copy only, never symlink — every worktree gets an independent copy.
#   2. Tracked files win — paths tracked by git in the target worktree are
#      never overwritten; they are reported in the transcript instead.
#   3. Symlink escape prevention — source symlinks are skipped (never
#      dereferenced) and writes refuse to go through a symlink or a symlink
#      parent component inside the target worktree (lstat walk + O_NOFOLLOW).
#   4. Path traversal containment — patterns or paths escaping the source or
#      target worktree root (e.g. "../x") are rejected.
#   5. Non-fatal pattern reporting — unmatched patterns and unreadable files
#      are logged in the transcript and provisioning continues.
#   6. Owned-worktree-only hooks — .peers-env-setup.sh runs ONLY when --owned
#      is passed, never on attached user checkouts, and only after the
#      .worktreeinclude copy phase finishes.
#
# Zero external dependencies beyond bash, git and python3 (stdlib only).
# macOS bash 3.2 and Linux bash 5+ compatible.
#
# Exit codes:
#   0  provisioning succeeded (skips are non-fatal and reported)
#   1  provisioning errors occurred and/or the --owned setup hook failed
#   2  invalid CLI usage or missing prerequisites

set -euo pipefail

PROG="worktree-provision"

usage() {
  cat <<'EOF'
Usage:
  scripts/worktree-provision.sh --source <MAIN_REPO> --target <WORKTREE_DIR> [--owned] [--dry-run] [--json]

Copies untracked files matching <MAIN_REPO>/.worktreeinclude (gitignore-style
patterns) into WORKTREE_DIR as independent copies, then optionally runs the
worktree's .peers-env-setup.sh hook.

Options:
  --source <DIR>   Main repository checkout containing .worktreeinclude
  --target <DIR>   Existing git worktree directory to provision into
  --owned          Assert the target is an agent-owned worktree; ONLY then may
                   .peers-env-setup.sh be executed (after copying). Never pass
                   this for a user's attached checkout.
  --dry-run        Report what would happen without writing any file and
                   without executing any hook
  --json           Emit a machine-readable JSON transcript on stdout (hook and
                   error output goes to stderr)
  -h, --help       Show this help message and exit 0

Transcript JSON fields:
  copied            list of files copied (planned copies when --dry-run)
  skipped_tracked   list of matched paths that are git-tracked in the target
  skipped_symlink   list of matched source paths that are symlinks (skipped)
  skipped_missing   list of patterns that matched no file
  errors            list of non-fatal error messages (blocked writes, ...)
  setup_ran         bool: whether .peers-env-setup.sh was executed
  setup_exit_code   int or null: exit status of the setup hook
  dry_run           bool: whether --dry-run was in effect

Exit codes:
  0  success   1  errors / hook failure   2  usage or prerequisite failure

Examples:
  scripts/worktree-provision.sh --source ~/code/myrepo --target ~/code/myrepo-wt
  scripts/worktree-provision.sh --source . --target ../wt-agent --owned --json
  scripts/worktree-provision.sh --source . --target ../wt-agent --dry-run
EOF
}

SOURCE=""
TARGET=""
OWNED=0
DRY_RUN=0
JSON=0

while [[ $# -gt 0 ]]; do
  arg="$1"
  val=""
  inline=0
  if [[ "$arg" == --*=* ]]; then
    val="${arg#*=}"
    arg="${arg%%=*}"
    inline=1
  fi
  case "$arg" in
    --source)
      if [[ $inline -eq 0 ]]; then
        if [[ $# -lt 2 ]]; then
          echo "$PROG: error: --source requires a value" >&2
          exit 2
        fi
        val="$2"
        shift
      fi
      SOURCE="$val"
      ;;
    --target)
      if [[ $inline -eq 0 ]]; then
        if [[ $# -lt 2 ]]; then
          echo "$PROG: error: --target requires a value" >&2
          exit 2
        fi
        val="$2"
        shift
      fi
      TARGET="$val"
      ;;
    --owned)
      OWNED=1
      ;;
    --dry-run)
      DRY_RUN=1
      ;;
    --json)
      JSON=1
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "$PROG: error: unknown option: $arg" >&2
      usage >&2
      exit 2
      ;;
  esac
  shift
done

if [[ -z "$SOURCE" ]]; then
  echo "$PROG: error: --source is required" >&2
  exit 2
fi
if [[ -z "$TARGET" ]]; then
  echo "$PROG: error: --target is required" >&2
  exit 2
fi
if [[ ! -d "$SOURCE" ]]; then
  echo "$PROG: error: --source is not an existing directory: $SOURCE" >&2
  exit 2
fi
if [[ ! -d "$TARGET" ]]; then
  echo "$PROG: error: --target is not an existing directory: $TARGET" >&2
  exit 2
fi
if ! command -v git >/dev/null 2>&1; then
  echo "$PROG: error: git is required but not found in PATH" >&2
  exit 2
fi
if ! command -v python3 >/dev/null 2>&1; then
  echo "$PROG: error: python3 is required but not found in PATH" >&2
  exit 2
fi

# The bash layer handles CLI/usage validation; the python3 engine below owns
# pattern matching, git interrogation, the security-critical copy path
# (lstat component walks + O_NOFOLLOW) and the transcript.
exec python3 - "$SOURCE" "$TARGET" "$OWNED" "$DRY_RUN" "$JSON" <<'BB08_PY_ENGINE'
#!/usr/bin/env python3
"""worktree-provision engine — see scripts/worktree-provision.sh header."""

import fnmatch
import json
import os
import stat
import subprocess
import sys

CHUNK = 1024 * 1024
O_NOFOLLOW = getattr(os, "O_NOFOLLOW", 0)
PROG = "worktree-provision"


class GitError(Exception):
    pass


class PatternError(Exception):
    pass


def die(msg, code=2):
    sys.stderr.write("%s: error: %s\n" % (PROG, msg))
    sys.exit(code)


def lstat(path):
    try:
        return os.lstat(path)
    except OSError:
        return None


def is_symlink(st):
    return st is not None and stat.S_ISLNK(st.st_mode)


def is_regular(st):
    return st is not None and stat.S_ISREG(st.st_mode)


def is_dir(st):
    return st is not None and stat.S_ISDIR(st.st_mode)


def run_git(args, cwd):
    proc = subprocess.run(
        ["git", "-C", cwd] + list(args),
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    if proc.returncode != 0:
        raise GitError(
            "git %s failed in %s: %s"
            % (
                " ".join(args),
                cwd,
                proc.stderr.decode("utf-8", "replace").strip(),
            )
        )
    return proc.stdout.decode("utf-8", "surrogateescape")


def git_list0(cwd, extra=()):
    out = run_git(["ls-files", "-z"] + list(extra), cwd)
    return [p for p in out.split("\0") if p]


def under(root_real, path):
    rp = os.path.realpath(path)
    return rp == root_real or rp.startswith(root_real + os.sep)


class Pattern(object):
    __slots__ = ("raw", "negated", "dir_only", "anchored", "segs")

    def __init__(self, raw, negated, dir_only, anchored, segs):
        self.raw = raw
        self.negated = negated
        self.dir_only = dir_only
        self.anchored = anchored
        self.segs = segs


def parse_include_line(line):
    """Parse one .worktreeinclude line into a Pattern (or None to skip)."""
    text = line.rstrip()
    if text == "":
        return None
    if text.startswith("\\#"):
        text = text[1:]
    elif text.startswith("#"):
        return None
    negated = False
    if text.startswith("\\!"):
        text = text[1:]
    elif text.startswith("!"):
        negated = True
        text = text[1:]
    if text == "":
        return None
    dir_only = text.endswith("/")
    if dir_only:
        text = text[:-1]
    if text == "":
        return None
    anchored = "/" in text
    if anchored:
        text = text.lstrip("/")
        if text == "":
            return None
    segs = text.split("/")
    for seg in segs:
        if seg in ("", ".", ".."):
            # Invariant 4: never let a pattern climb out of the worktree root.
            raise PatternError("segment %r is empty, '.', or '..'" % seg)
    return Pattern(line.rstrip(), negated, dir_only, anchored, segs)


def segs_match(pat_segs, segs):
    """Anchored full match of pattern segments against path segments.

    A '**' segment matches zero or more whole path segments; every other
    segment is a glob matched with fnmatch semantics within that segment.
    """
    n = len(pat_segs)
    m = len(segs)
    dp = [[False] * (m + 1) for _ in range(n + 1)]
    dp[n][m] = True
    for i in range(n - 1, -1, -1):
        seg = pat_segs[i]
        for j in range(m, -1, -1):
            if seg == "**":
                dp[i][j] = dp[i + 1][j] or (j < m and dp[i][j + 1])
            else:
                dp[i][j] = (
                    j < m
                    and fnmatch.fnmatchcase(segs[j], seg)
                    and dp[i + 1][j + 1]
                )
    return dp[0][0]


def match_from(pat, segs):
    """Match a pattern against one concrete path (segment list)."""
    if pat.anchored:
        return segs_match(pat.segs, segs)
    # Basename pattern: try every suffix of the path.
    for start in range(len(segs)):
        if segs_match(pat.segs, segs[start:]):
            return True
    return False


def pattern_applies(pat, fsegs):
    """Does this pattern apply to the file at fsegs (last seg = filename)?

    - dir-only patterns (trailing '/') match via a proper ancestor directory.
    - plain patterns match the file itself or an ancestor directory (which
      includes the directory's contents).
    """
    if not pat.dir_only and match_from(pat, fsegs):
        return True
    for k in range(1, len(fsegs)):
        if match_from(pat, fsegs[:k]):
            return True
    return False


def include_decision(fsegs, patterns, matched):
    """gitignore-style last-match-wins decision for one file path."""
    include = False
    for idx, pat in enumerate(patterns):
        if pattern_applies(pat, fsegs):
            matched[idx] = True
            include = not pat.negated
    return include


def load_patterns(root, errors):
    """Parse <root>/.worktreeinclude; returns (patterns, have_include)."""
    include_path = os.path.join(root, ".worktreeinclude")
    patterns = []
    st = lstat(include_path)
    if st is None:
        return patterns, False
    if not is_regular(st):
        errors.append(
            ".worktreeinclude is not a regular non-symlink file — "
            "pattern parsing skipped"
        )
        return patterns, False
    try:
        fd = os.open(include_path, os.O_RDONLY | O_NOFOLLOW)
    except OSError as exc:
        errors.append("cannot read .worktreeinclude: %s" % exc)
        return patterns, True
    lines = []
    try:
        with os.fdopen(fd, "r", encoding="utf-8", errors="replace") as fh:
            lines = fh.read().split("\n")
    except OSError as exc:
        errors.append("cannot read .worktreeinclude: %s" % exc)
        return patterns, True
    for line in lines:
        try:
            pat = parse_include_line(line)
        except PatternError as exc:
            errors.append(
                "rejected pattern (escapes worktree root): %s (%s)"
                % (line.strip(), exc)
            )
            continue
        if pat is not None:
            patterns.append(pat)
    return patterns, True


def main(argv):
    if len(argv) != 6:
        die("internal error: expected 5 engine arguments")
    source_arg, target_arg, owned_s, dry_s, json_s = argv[1:6]
    owned = owned_s == "1"
    dry = dry_s == "1"
    json_mode = json_s == "1"

    if not os.path.isdir(source_arg):
        die("--source is not an existing directory: %s" % source_arg)
    if not os.path.isdir(target_arg):
        die("--target is not an existing directory: %s" % target_arg)

    try:
        root = run_git(["rev-parse", "--show-toplevel"], source_arg).strip()
    except GitError as exc:
        die("--source is not a usable git repository: %s" % exc)
    try:
        tracked_tgt = set(git_list0(target_arg))
    except GitError:
        die("--target is not a usable git worktree: %s" % target_arg)
    others = git_list0(root, ["--others"])
    tracked_src = set(git_list0(root))

    root_real = os.path.realpath(root)
    target_real = os.path.realpath(target_arg)
    if root_real == target_real:
        die("--target must be a different directory from the source repository")

    errors = []
    patterns, have_include = load_patterns(root, errors)
    matched = [False] * len(patterns)

    copied = []
    skipped_tracked = []
    skipped_symlink = []

    def source_check(rel):
        """Invariant 3/4 checks on the source side.

        Returns (mode, None) when safe to read, else (None, reason) with the
        special reason 'SYMLINK' when a symlink was involved.
        """
        parts = rel.split("/")
        cur = root
        for part in parts[:-1]:
            cur = os.path.join(cur, part)
            st = lstat(cur)
            if st is None:
                return None, "source directory is missing: %s" % rel
            if is_symlink(st):
                return None, "SYMLINK"
            if not is_dir(st):
                return None, "source path component is not a directory: %s" % cur
        src = os.path.join(root, rel)
        st = lstat(src)
        if st is None:
            return None, "source file is missing: %s" % rel
        if is_symlink(st):
            return None, "SYMLINK"
        if not is_regular(st):
            return None, "source path is not a regular file: %s" % rel
        if not under(root_real, src):
            return None, "source path escapes repository root: %s" % rel
        return stat.S_IMODE(st.st_mode) & 0o777, None

    def target_prepare(rel):
        """Invariant 3/4 checks + directory creation on the target side.

        Returns (True, None) when a write is safe, else (False, reason).
        Never writes through a symlink or a symlink parent component.
        """
        parts = rel.split("/")
        cur = target_arg
        for part in parts[:-1]:
            cur = os.path.join(cur, part)
            st = lstat(cur)
            if st is None:
                if dry:
                    continue
                try:
                    os.mkdir(cur, 0o755)
                except FileExistsError:
                    st = lstat(cur)
                    if st is None or not is_dir(st):
                        return (
                            False,
                            "blocked target path component: %s" % cur,
                        )
                    continue
                except OSError as exc:
                    return False, "cannot create directory %s: %s" % (cur, exc)
                st = lstat(cur)
                if st is None or is_symlink(st) or not is_dir(st):
                    return False, "blocked target path component: %s" % cur
                continue
            if is_symlink(st):
                return False, "target symlink parent blocked: %s" % cur
            if not is_dir(st):
                return False, "target path component is not a directory: %s" % cur
        dst = os.path.join(target_arg, rel)
        st = lstat(dst)
        if st is not None:
            if is_symlink(st):
                return False, "target symlink blocked: %s" % dst
            if is_dir(st):
                return False, "target path is a directory: %s" % dst
            if not is_regular(st):
                return False, "target path is not a regular file: %s" % dst
            if not under(target_real, dst):
                return False, "target path escapes worktree root: %s" % dst
        return True, None

    def copy_file(rel, mode):
        """Invariant 1/2/3 copy: O_NOFOLLOW on both ends, mode without SUID/SGID."""
        src = os.path.join(root, rel)
        dst = os.path.join(target_arg, rel)
        try:
            sfd = os.open(src, os.O_RDONLY | O_NOFOLLOW)
        except OSError as exc:
            return "cannot open source file %s: %s" % (rel, exc)
        try:
            try:
                dfd = os.open(
                    dst,
                    os.O_WRONLY | os.O_CREAT | os.O_TRUNC | O_NOFOLLOW,
                    mode,
                )
            except OSError as exc:
                return "cannot open target file %s: %s" % (rel, exc)
            try:
                try:
                    os.fchmod(dfd, mode)
                except OSError:
                    pass
                while True:
                    chunk = os.read(sfd, CHUNK)
                    if not chunk:
                        break
                    view = memoryview(chunk)
                    while view:
                        written = os.write(dfd, view)
                        view = view[written:]
                return None
            finally:
                os.close(dfd)
        finally:
            os.close(sfd)

    # Invariant 2: report tracked source files that match, never copy them.
    for rel in sorted(tracked_src):
        if include_decision(rel.split("/"), patterns, matched):
            skipped_tracked.append(rel)

    for rel in others:
        if not include_decision(rel.split("/"), patterns, matched):
            continue
        if rel in tracked_tgt:
            skipped_tracked.append(rel)
            continue
        mode, reason = source_check(rel)
        if mode is None:
            if reason == "SYMLINK":
                skipped_symlink.append(rel)
            else:
                errors.append(reason)
            continue
        ok, reason = target_prepare(rel)
        if not ok:
            errors.append(reason)
            continue
        if dry:
            copied.append(rel)
            continue
        err = copy_file(rel, mode)
        if err is not None:
            errors.append(err)
            continue
        copied.append(rel)

    # Invariant 5: report patterns that matched nothing.
    skipped_missing = [pat.raw for idx, pat in enumerate(patterns) if not matched[idx]]

    # Invariant 6: setup hook only on --owned, only after copying finished.
    setup_ran = False
    setup_exit_code = None
    hook_rel = ".peers-env-setup.sh"
    hook_path = os.path.join(target_arg, hook_rel)
    if owned:
        st_hook = lstat(hook_path)
        if st_hook is None:
            pass  # no hook present — nothing to do
        elif not is_regular(st_hook):
            errors.append(
                "setup hook %s is not a regular non-symlink file — "
                "refused to run" % hook_rel
            )
        elif dry:
            pass  # --dry-run executes nothing
        elif os.path.dirname(os.path.realpath(hook_path)) != target_real:
            errors.append(
                "setup hook %s is not inside --target — refused to run" % hook_rel
            )
        else:
            proc = subprocess.run(
                ["env", "bash", "./" + hook_rel],
                cwd=target_arg,
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
            )
            out = proc.stdout.decode("utf-8", "replace")
            if out:
                sys.stderr.write(out)
                if not out.endswith("\n"):
                    sys.stderr.write("\n")
            setup_ran = True
            setup_exit_code = proc.returncode

    exit_code = 0
    if errors:
        exit_code = 1
    if setup_exit_code is not None and setup_exit_code != 0:
        exit_code = 1

    for err in errors:
        sys.stderr.write("%s: %s\n" % (PROG, err))

    if json_mode:
        transcript = {
            "copied": copied,
            "skipped_tracked": skipped_tracked,
            "skipped_symlink": skipped_symlink,
            "skipped_missing": skipped_missing,
            "errors": errors,
            "setup_ran": setup_ran,
            "setup_exit_code": setup_exit_code,
            "dry_run": dry,
        }
        sys.stdout.write(json.dumps(transcript, indent=2, sort_keys=True) + "\n")
    else:
        out = []
        out.append(
            "worktree-provision: %s -> %s%s%s"
            % (
                root,
                target_arg,
                " [owned]" if owned else "",
                " [dry-run]" if dry else "",
            )
        )
        if not have_include:
            out.append("no .worktreeinclude found — nothing to copy")
        out.append("copied %d file(s)" % len(copied))
        for rel in copied:
            out.append("  + %s" % rel)
        if skipped_tracked:
            out.append(
                "skipped (tracked in target, never overwritten): %d"
                % len(skipped_tracked)
            )
            for rel in skipped_tracked:
                out.append("  = %s" % rel)
        if skipped_symlink:
            out.append(
                "skipped (symlink in source, never dereferenced): %d"
                % len(skipped_symlink)
            )
            for rel in skipped_symlink:
                out.append("  ~ %s" % rel)
        if skipped_missing:
            out.append("unmatched patterns: %d" % len(skipped_missing))
            for raw in skipped_missing:
                out.append("  ? %s" % raw)
        if owned:
            if setup_ran:
                out.append(
                    "setup hook: ran, exit %d" % setup_exit_code
                )
            elif dry:
                out.append("setup hook: would run (--dry-run, not executed)")
            elif any("setup hook" in e for e in errors):
                out.append("setup hook: refused (see errors on stderr)")
            else:
                out.append("setup hook: not found")
        else:
            out.append("setup hook: not run (--owned not passed)")
        if dry:
            out.append("DRY RUN: no files were written and no hooks ran")
        sys.stdout.write("\n".join(out) + "\n")

    sys.exit(exit_code)


if __name__ == "__main__":
    main(sys.argv)
BB08_PY_ENGINE
