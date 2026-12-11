# Worktree Provisioning & Managed Hooks

`scripts/worktree-provision.sh` and `scripts/worktree-teardown.sh` give
agent-owned git worktrees the same untracked local files the main checkout
has (`.env`, developer certificates, local config, …) without ever leaking
files out of the repository or mutating the main checkout.

The provisioning contract is intentionally conservative: **copy only, never
symlink**, **tracked files win**, and **hooks run only on owned worktrees**.

## Contents

- [Quick start](#quick-start)
- [Security invariants](#security-invariants)
- [`worktree-provision.sh`](#worktree-provisionsh)
- [`.worktreeinclude` grammar](#worktreeinclude-grammar)
- [Provision transcript (JSON)](#provision-transcript-json)
- [Setup & teardown hooks](#setup--teardown-hooks)
- [`worktree-teardown.sh`](#worktree-teardownsh)
- [Teardown status (JSON)](#teardown-status-json)
- [Exit codes](#exit-codes)
- [Limitations](#limitations)

## Quick start

```bash
# one-time: declare what untracked state should follow into worktrees
cp .worktreeinclude.example .worktreeinclude
$EDITOR .worktreeinclude

# create an agent-owned worktree, then provision it
git worktree add ../myrepo-agent
scripts/worktree-provision.sh --source . --target ../myrepo-agent --owned

# when the agent is done with the worktree
scripts/worktree-teardown.sh --target ../myrepo-agent --owned
git worktree remove ../myrepo-agent
```

Both scripts need nothing beyond `bash`, `git` and `python3` (stdlib only).
They run on macOS bash 3.2 and Linux bash 5+.

## Security invariants

All six invariants are enforced by `worktree-provision.sh` (and 3 & 6 by
`worktree-teardown.sh`) and are covered by
`tests/test_worktree_provision.py`:

1. **Copy only, never symlink.** Every provisioned file is an independent
   byte copy in the worktree. Editing it inside the worktree can never
   mutate the main checkout, and vice versa.
2. **Tracked files win.** A path that is git-tracked in the target worktree
   is never overwritten, even when an include pattern matches it. Such paths
   are reported in `skipped_tracked`. This also covers the divergent-branch
   case: a file untracked in the main checkout but tracked in the worktree's
   branch is skipped.
3. **Symlink escape prevention.**
   - Source side: symlinks (and any file reached through a symlinked parent
     component) are skipped and listed in `skipped_symlink`. They are never
     dereferenced, so no file outside the repository can leak in.
   - Target side: a write is refused when the destination itself is a
     symlink or when any parent component of the destination *inside the
     worktree* is a symlink. Both an `lstat` walk over every component and
     `open(..., O_NOFOLLOW)` are used, so provisioning never writes through
     a symlink outside the worktree.
   - The worktree root and repository root themselves may be reached
     through symlinked directories the *caller* chose (e.g. `/tmp` on
     macOS); only components *inside* the roots are policed.
4. **Path traversal containment.** Include patterns containing `..` (or
   empty/`.` segments) are rejected, and every resolved source/target path
   is verified to stay inside its root.
5. **Non-fatal pattern reporting.** Unmatched patterns, unreadable files
   and blocked writes are recorded in the transcript; provisioning always
   continues with the remaining files.
6. **Owned-worktree-only hooks.** `.peers-env-setup.sh` and
   `.peers-env-teardown.sh` execute only when the caller passes `--owned`,
   which asserts the worktree is agent-created and agent-managed. Never
   pass `--owned` for a user's attached checkout. The setup hook runs only
   AFTER the `.worktreeinclude` copy phase finishes; the teardown hook runs
   before worktree removal.

## `worktree-provision.sh`

```
scripts/worktree-provision.sh --source <MAIN_REPO> --target <WORKTREE_DIR> \
  [--owned] [--dry-run] [--json]
```

- `--source <DIR>` — main repository checkout that contains
  `.worktreeinclude`. Resolved to the git top-level directory.
- `--target <DIR>` — existing git worktree to provision. Must be a usable
  git checkout so "tracked files win" can be enforced.
- `--owned` — allow the `.peers-env-setup.sh` hook to run (see
  [Setup & teardown hooks](#setup--teardown-hooks)).
- `--dry-run` — perform zero filesystem writes and execute no hooks; the
  transcript lists the files that would be copied.
- `--json` — print the machine-readable transcript below on stdout; errors
  and hook output go to stderr. `--source=X` / `--target=X` forms are also
  accepted.

What it does, in order:

1. Resolves the source repository root and reads
   `<MAIN_REPO>/.worktreeinclude` (missing file = no-op success).
2. Enumerates untracked files in the source (`git ls-files --others`,
   which includes gitignored files) and evaluates the include patterns.
3. Copies matched files, enforcing all invariants. Modes are preserved as
   `mode & 0o777` — SUID/SGID/sticky bits are stripped.
4. When `--owned` is passed and `.peers-env-setup.sh` exists in the target
   as a regular non-symlink file, runs it with `env bash` and the worktree
   as cwd (unless `--dry-run`), recording its exit status.

## `.worktreeinclude` grammar

One pattern per line, evaluated gitignore-style with **last match wins**:

| Element | Meaning |
| --- | --- |
| blank line | ignored |
| `# comment` | ignored (`\#` escapes a literal `#`) |
| `!pattern` | negates an earlier match (`\!` escapes a literal `!`) |
| trailing `/` | matches directories recursively (their contents) |
| pattern without `/` | matches the basename at any depth |
| pattern with `/` | anchored to the repository root (leading `/` stripped) |
| `*`, `?` | glob, never crossing `/` |
| `**` | whole path segment only: matches zero or more segments |
| `[abc]`, `[!a-z]` | character class (negation with `!`) |

A pattern that matches a directory also includes everything inside it (this
is how `certs/` or a bare `tools-local` works). Patterns with `..`, `.` or
empty segments are rejected as path-escape attempts (invariant 4). Only
**untracked** files are ever copied; git-tracked files are reported, not
overwritten.

## Provision transcript (JSON)

`--json` prints one object; the seven brief-mandated fields plus `dry_run`:

```json
{
  "copied": ["certs/dev.pem", ".env"],
  "skipped_tracked": ["config/local.yaml"],
  "skipped_symlink": ["link.env"],
  "skipped_missing": ["deploy.key"],
  "errors": ["target symlink blocked: /wt/.env"],
  "setup_ran": true,
  "setup_exit_code": 0,
  "dry_run": false
}
```

- `copied` — files copied (with `--dry-run`: files that would be copied).
- `skipped_tracked` — matched paths tracked in the target worktree (and
  matched paths tracked in the source), never overwritten.
- `skipped_symlink` — matched source paths that are symlinks, skipped.
- `skipped_missing` — patterns that matched no file at all.
- `errors` — blocked writes, unreadable/vanished files, rejected patterns,
  refused hooks (provisioning continued despite them).
- `setup_ran` / `setup_exit_code` — whether the setup hook executed and its
  exit status (`null` when not run).
- `dry_run` — whether `--dry-run` was in effect.

## Setup & teardown hooks

- `<WORKTREE>/.peers-env-setup.sh` — executed by the provisioner, only with
  `--owned`, only after all copying finished, with `env bash` and the
  worktree as cwd. Its stdout/stderr are forwarded to the provisioner's
  stderr (so `--json` output stays clean) and its exit status lands in the
  transcript.
- `<WORKTREE>/.peers-env-teardown.sh` — executed by the teardown script,
  only with `--owned`, before you remove the worktree. Same execution rules.

Both hooks must be regular non-symlink files directly inside the worktree;
anything else is refused and reported. Neither script ever removes the
worktree — run `git worktree remove` yourself after the teardown hook.

## `worktree-teardown.sh`

```
scripts/worktree-teardown.sh --target <WORKTREE_DIR> [--owned] [--dry-run] [--json]
```

Runs `<WORKTREE_DIR>/.peers-env-teardown.sh` (with `env bash`, cwd = the
worktree) only when `--owned` is passed and the hook is a regular
non-symlink file inside the worktree. `--dry-run` reports without executing.
`--json` prints the status object below on stdout (hook output goes to
stderr). `--target=X` form is also accepted.

## Teardown status (JSON)

```json
{
  "target": "/path/to/worktree",
  "owned": true,
  "dry_run": false,
  "hook_found": true,
  "hook_ran": true,
  "hook_exit_code": 0,
  "status": "ok",
  "errors": []
}
```

`status` is one of: `ok`, `skipped_not_owned`, `skipped_no_hook`,
`refused_hook_symlink`, `refused_hook_type`, `dry_run_would_run`,
`hook_failed`.

## Exit codes

Both scripts use the same scheme:

| Code | Meaning |
| --- | --- |
| 0 | success — hook ran fine, or nothing needed to run (skips are non-fatal) |
| 1 | errors occurred and/or a hook ran and failed (see the transcript/status) |
| 2 | invalid CLI usage or missing prerequisites |

## Limitations

- Source candidates come from `git ls-files --others` in the source
  checkout, so untracked files ignored by nested `.gitignore`s are still
  candidates (by design — `.env` is usually gitignored), while files inside
  nested git repositories are not.
- Directory mtimes and xattrs are not preserved; file mode is preserved as
  `mode & 0o777` and content is byte-copied.
- The symlink defenses combine an `lstat` walk with `O_NOFOLLOW` writes.
  Like all `lstat`-then-`open` schemes this is not a hard guarantee against
  an adversary racing the provisioner on the same filesystem, but it blocks
  every static symlink escape.
- Provisioning does not copy into a worktree whose target equals the source
  repository root (refused, exit 2) and requires the target to be a usable
  git checkout.
