#!/usr/bin/env bash
# scripts/worktree-teardown.sh — Owned-worktree teardown hook runner.
#
# Runs <WORKTREE_DIR>/.peers-env-teardown.sh ONLY when --owned is passed (the
# caller asserts this is an agent-owned worktree, never a user's attached
# checkout) and only if the hook is a regular non-symlink file directly inside
# <WORKTREE_DIR>. This script does NOT remove the worktree itself — callers
# should run the hook first, then `git worktree remove` at their leisure.
#
# Security invariants (see docs/worktree-hooks.md for the full contract):
#   3. The hook is never executed when it is a symlink or a non-regular file
#      (checked with lstat semantics: [[ -L ]] before any -f test).
#   6. The hook runs ONLY on owned worktrees (--owned); without it the hook is
#      not even inspected.
#
# Zero external dependencies beyond bash. macOS bash 3.2 and Linux bash 5+
# compatible (`set -euo pipefail`, empty-array safe expansions).
#
# Exit codes:
#   0  teardown hook ran successfully, or nothing needed to run
#   1  teardown hook ran and failed, or the hook was refused (symlink/type)
#   2  invalid CLI usage

set -euo pipefail

PROG="worktree-teardown"
HOOK_NAME=".peers-env-teardown.sh"

usage() {
  cat <<'EOF'
Usage:
  scripts/worktree-teardown.sh --target <WORKTREE_DIR> [--owned] [--dry-run] [--json]

Runs <WORKTREE_DIR>/.peers-env-teardown.sh (with `env bash`, cwd = the
worktree) when --owned is passed, in preparation for worktree removal. The
worktree itself is NOT removed by this script.

Options:
  --target <DIR>   Existing worktree directory containing the hook
  --owned          Assert the target is an agent-owned worktree; the hook runs
                   ONLY with this flag. Never pass it for a user's attached
                   checkout.
  --dry-run        Report what would happen without executing the hook
  --json           Emit a machine-readable JSON status object on stdout (hook
                   output goes to stderr)
  -h, --help       Show this help message and exit 0

Status JSON fields:
  target          the worktree directory (as passed)
  owned           bool: whether --owned was passed
  dry_run         bool: whether --dry-run was in effect
  hook_found      bool: whether .peers-env-teardown.sh exists in the target
  hook_ran        bool: whether the hook was executed
  hook_exit_code  int or null: exit status of the hook
  status          ok | skipped_not_owned | skipped_no_hook |
                  refused_hook_symlink | refused_hook_type |
                  dry_run_would_run | hook_failed
  errors          list of human-readable error strings

Exit codes:
  0  hook ran fine or nothing needed to run
  1  hook failed or was refused (symlink / wrong type)
  2  invalid CLI usage

Examples:
  scripts/worktree-teardown.sh --target ~/code/myrepo-wt --owned --json
  scripts/worktree-teardown.sh --target ../wt-agent --owned --dry-run
EOF
}

json_escape() {
  # Escape a string for embedding inside a JSON double-quoted string.
  local s="$1"
  s="${s//\\/\\\\}"
  s="${s//\"/\\\"}"
  s="${s//$'\n'/\\n}"
  s="${s//$'\r'/\\r}"
  s="${s//$'\t'/\\t}"
  printf '%s' "$s"
}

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

if [[ -z "$TARGET" ]]; then
  echo "$PROG: error: --target is required" >&2
  exit 2
fi
if [[ ! -d "$TARGET" ]]; then
  echo "$PROG: error: --target is not an existing directory: $TARGET" >&2
  exit 2
fi

HOOK_PATH="$TARGET/$HOOK_NAME"

hook_found=0
if [[ -e "$HOOK_PATH" || -L "$HOOK_PATH" ]]; then
  hook_found=1
fi

hook_ran=0
hook_exit=""
status=""
errors=()

if [[ $OWNED -eq 0 ]]; then
  # Invariant 6: never run (nor inspect) hooks on non-owned worktrees.
  status="skipped_not_owned"
elif [[ $hook_found -eq 0 ]]; then
  status="skipped_no_hook"
elif [[ -L "$HOOK_PATH" ]]; then
  # Invariant 3: a symlinked hook could point outside the worktree — refuse.
  errors+=("teardown hook $HOOK_NAME is a symlink — refused to run")
  status="refused_hook_symlink"
elif [[ ! -f "$HOOK_PATH" || -d "$HOOK_PATH" ]]; then
  errors+=("teardown hook $HOOK_NAME is not a regular file — refused to run")
  status="refused_hook_type"
else
  if [[ $DRY_RUN -eq 1 ]]; then
    status="dry_run_would_run"
  else
    # Regular non-symlink file directly inside $TARGET (by construction the
    # only component between the worktree root and the hook is the root).
    set +e
    (
      cd "$TARGET" && env bash "./$HOOK_NAME"
    ) >&2
    hook_rc=$?
    set -e
    hook_ran=1
    hook_exit="$hook_rc"
    if [[ $hook_rc -eq 0 ]]; then
      status="ok"
    else
      status="hook_failed"
    fi
  fi
fi

exit_code=0
if [[ "$status" == "hook_failed" ]]; then
  exit_code=1
fi
if [[ ${#errors[@]} -gt 0 ]]; then
  exit_code=1
  for e in ${errors[@]+"${errors[@]}"}; do
    echo "$PROG: error: $e" >&2
  done
fi

if [[ $JSON -eq 1 ]]; then
  hook_exit_json="null"
  if [[ -n "$hook_exit" ]]; then
    hook_exit_json="$hook_exit"
  fi
  owned_json="false"
  if [[ $OWNED -eq 1 ]]; then
    owned_json="true"
  fi
  dry_json="false"
  if [[ $DRY_RUN -eq 1 ]]; then
    dry_json="true"
  fi
  found_json="false"
  if [[ $hook_found -eq 1 ]]; then
    found_json="true"
  fi
  ran_json="false"
  if [[ $hook_ran -eq 1 ]]; then
    ran_json="true"
  fi
  errors_json="["
  n=0
  for e in ${errors[@]+"${errors[@]}"}; do
    if [[ $n -gt 0 ]]; then
      errors_json+=","
    fi
    errors_json+="\"$(json_escape "$e")\""
    n=$((n + 1))
  done
  errors_json+="]"
  printf '{"target":"%s","owned":%s,"dry_run":%s,"hook_found":%s,"hook_ran":%s,"hook_exit_code":%s,"status":"%s","errors":%s}\n' \
    "$(json_escape "$TARGET")" \
    "$owned_json" \
    "$dry_json" \
    "$found_json" \
    "$ran_json" \
    "$hook_exit_json" \
    "$status" \
    "$errors_json"
else
  echo "worktree-teardown: target=$TARGET$([[ $OWNED -eq 1 ]] && printf ' [owned]')$([[ $DRY_RUN -eq 1 ]] && printf ' [dry-run]')"
  case "$status" in
    ok)
      echo "teardown hook: ran, exit $hook_exit"
      ;;
    hook_failed)
      echo "teardown hook: FAILED, exit $hook_exit"
      ;;
    dry_run_would_run)
      echo "teardown hook: would run (--dry-run, not executed)"
      ;;
    skipped_not_owned)
      echo "teardown hook: not run (--owned not passed)"
      ;;
    skipped_no_hook)
      echo "teardown hook: not found"
      ;;
    refused_hook_symlink)
      echo "teardown hook: refused (symlink)"
      ;;
    refused_hook_type)
      echo "teardown hook: refused (not a regular file)"
      ;;
  esac
  echo "status: $status"
  if [[ $DRY_RUN -eq 1 && "$status" != "dry_run_would_run" ]]; then
    echo "DRY RUN: nothing was executed"
  fi
fi

exit "$exit_code"
