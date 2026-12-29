#!/usr/bin/env sh
# peers-team macOS/Linux binary installer.
# One-line install:
#   curl -fsSL https://raw.githubusercontent.com/insightflo/peers-team/main/scripts/install.sh | sh
#
# The script is intentionally POSIX-sh compatible because the one-line form pipes
# into `sh`. It never writes shell rc files and never prints secrets.

set -eu
# Enable pipefail where the executing shell supports it (bash/ksh/zsh); POSIX
# shells such as dash simply continue with `set -eu`.
if (set -o pipefail) 2>/dev/null; then
  set -o pipefail
fi

REPO="insightflo/peers-team"
RELEASES_URL="${PEERS_TEAM_RELEASES_URL:-https://github.com/${REPO}/releases}"
RELEASES_URL="${RELEASES_URL%/}"
VERSION="${PEERS_TEAM_VERSION:-}"
VERSION_EXPLICIT=0
PREFIX="${PREFIX:-$HOME/.local/bin}"
DRY_RUN=0
UNINSTALL=0
YES=0

usage() {
  cat <<'EOF'
Usage:
  scripts/install.sh [--version <tag>] [--prefix <dir>] [--yes]
  scripts/install.sh --dry-run [--version <tag>] [--prefix <dir>]
  scripts/install.sh --uninstall [--prefix <dir>] [--yes]

Options:
  --dry-run          Print exact URLs and planned writes; performs zero downloads/writes
  --version <tag>    Release tag to install (default: latest published release)
  --prefix <dir>     Binary install directory (default: $HOME/.local/bin)
  --uninstall        Remove teamd, peers-relay, and peers-reporter from prefix
  --yes              Non-interactive yes for uninstall confirmation
  -h, --help         Show this help message

Examples:
  curl -fsSL https://raw.githubusercontent.com/insightflo/peers-team/main/scripts/install.sh | sh
  sh scripts/install.sh --dry-run --version <tag> --prefix "$HOME/.local/bin"
  sh scripts/install.sh --uninstall --yes
EOF
}

die() {
  printf '[install] ERROR: %s\n' "$*" >&2
  exit 1
}

warn() {
  printf '[install] WARNING: %s\n' "$*" >&2
}

info() {
  printf '[install] %s\n' "$*"
}

parse_args() {
  while [ "$#" -gt 0 ]; do
    arg="$1"
    val=""
    has_eq=0
    case "$arg" in
      --*=*)
        val="${arg#*=}"
        arg="${arg%%=*}"
        has_eq=1
        ;;
    esac

    case "$arg" in
      -h|--help)
        usage
        exit 0
        ;;
      --dry-run)
        DRY_RUN=1
        ;;
      --yes|-y)
        YES=1
        ;;
      --uninstall)
        UNINSTALL=1
        ;;
      --version)
        if [ "$has_eq" -eq 0 ]; then
          [ "$#" -ge 2 ] || die "Missing value for --version"
          val="$2"
          shift
        fi
        VERSION="$val"
        VERSION_EXPLICIT=1
        ;;
      --prefix)
        if [ -z "$val" ]; then
          [ "$#" -ge 2 ] || die "Missing value for --prefix"
          val="$2"
          shift
        fi
        PREFIX="$val"
        ;;
      *)
        die "Unknown argument: $1 (run with --help)"
        ;;
    esac
    shift
  done
}

detect_target() {
  os="$(uname -s 2>/dev/null || echo unknown)"
  arch="$(uname -m 2>/dev/null || echo unknown)"
  case "$os:$arch" in
    Darwin:arm64|Darwin:aarch64)
      printf '%s' 'macos-aarch64'
      ;;
    Linux:x86_64|Linux:amd64)
      printf '%s' 'linux-x86_64'
      ;;
    Linux:aarch64|Linux:arm64)
      printf '%s' 'linux-aarch64'
      ;;
    *)
      return 1
      ;;
  esac
}

have() {
  command -v "$1" >/dev/null 2>&1
}

checksum_tool() {
  if have sha256sum; then
    printf '%s' 'sha256sum'
  elif have shasum; then
    printf '%s' 'shasum -a 256'
  else
    return 1
  fi
}

sha256_file() {
  if have sha256sum; then
    sha256sum "$1" | awk '{print $1}'
  else
    shasum -a 256 "$1" | awk '{print $1}'
  fi
}

path_contains_prefix() {
  case ":${PATH}:" in
    *":${PREFIX}:"*) return 0 ;;
    *) return 1 ;;
  esac
}

path_snippet() {
  shell_name="$(basename "${SHELL:-sh}")"
  case "$shell_name" in
    fish)
      printf 'set -gx PATH "%s" $PATH' "$PREFIX"
      ;;
    *)
      printf 'export PATH="%s:$PATH"' "$PREFIX"
      ;;
  esac
}

nearest_existing_dir() {
  probe="$PREFIX"
  while [ ! -e "$probe" ]; do
    parent=$(dirname "$probe")
    if [ "$parent" = "$probe" ]; then
      break
    fi
    probe="$parent"
  done
  printf '%s' "$probe"
}

port_hint() {
  port="$1"
  if have lsof; then
    pid="$(lsof -nP -iTCP:"$port" -sTCP:LISTEN -t 2>/dev/null | head -n 1 || true)"
    if [ -n "$pid" ]; then
      warn "Port :$port is already listening (pid $pid). Choose another port or stop that process before first run."
      return
    fi
  elif have nc; then
    if nc -z 127.0.0.1 "$port" >/dev/null 2>&1; then
      warn "Port :$port appears occupied. Choose another port or stop the owning process before first run."
      return
    fi
  fi
  info "Preflight: port :$port appears free (hint only; no service was started)."
}

preflight() {
  missing=""
  for cmd in curl tar awk uname; do
    if ! have "$cmd"; then
      missing="$missing $cmd"
    fi
  done
  if ! checksum_tool >/dev/null 2>&1; then
    missing="$missing sha256sum/shasum"
  fi
  if [ -n "$missing" ]; then
    die "Missing required command(s):$missing. Install them with your OS package manager and retry."
  fi

  [ -n "$PREFIX" ] || die "Install prefix must not be empty."
  [ "$PREFIX" != "/" ] || die "Refusing to use / as install prefix."
  if [ -e "$PREFIX" ] && [ ! -d "$PREFIX" ]; then
    die "Install prefix exists but is not a directory: $PREFIX"
  fi
  parent_dir="$(nearest_existing_dir)"
  if [ ! -w "$parent_dir" ]; then
    die "Install prefix is not writable: $PREFIX (nearest existing directory: $parent_dir)"
  fi

  free_kb="$(df -Pk "$parent_dir" 2>/dev/null | awk 'NR==2 {print $4}' || true)"
  case "$free_kb" in
    ''|*[!0-9]*)
      ;;
    *)
      if [ "$free_kb" -lt 102400 ]; then
        warn "Less than 100 MiB free under $parent_dir; release download and extraction may fail."
      fi
      ;;
  esac

  port_hint 8787
  port_hint 7788
}

print_plan() {
  target="$1"
  asset="$2"
  url="$3"
  sums_url="$4"
  printf '\n[install] DRY-RUN — zero downloads and zero writes performed.\n'
  printf '  Version:       %s\n' "$VERSION"
  printf '  Target:        %s\n' "$target"
  printf '  Asset:         %s\n' "$asset"
  printf '  Download URL:  %s\n' "$url"
  printf '  Checksum URL:  %s\n' "$sums_url"
  printf '  Install dir:   %s\n' "$PREFIX"
  printf '  Binaries:      teamd peers-relay peers-reporter\n'
  if path_contains_prefix; then
    printf '  PATH:          %s is already in PATH\n' "$PREFIX"
  else
    printf '  PATH snippet:  %s\n' "$(path_snippet)"
  fi
}

confirm_uninstall() {
  if [ "$YES" -eq 1 ]; then
    return 0
  fi
  if [ -t 0 ]; then
    printf 'Remove teamd, peers-relay, and peers-reporter from %s? [y/N] ' "$PREFIX"
    read -r answer
    case "$answer" in
      y|Y|yes|YES) return 0 ;;
    esac
    die "Uninstall cancelled."
  fi
  die "Non-interactive uninstall requires --yes."
}

resolve_latest_version() {
  latest_url="${RELEASES_URL}/latest"
  if ! effective_url="$(curl -fsSL --max-redirs 5 --connect-timeout 10 --max-time 30 -o /dev/null -w '%{url_effective}' "$latest_url" 2>/dev/null)"; then
    return 1
  fi
  case "$effective_url" in
    */releases/tag/*)
      tag="${effective_url##*/releases/tag/}"
      tag="${tag%%\?*}"
      tag="${tag%%\#*}"
      tag="${tag%/}"
      ;;
    *)
      return 1
      ;;
  esac
  case "$tag" in
    ''|*/*|*[!A-Za-z0-9._-]*)
      return 1
      ;;
  esac
  printf '%s' "$tag"
}

parse_args "$@"

preflight

if [ "$UNINSTALL" -eq 1 ]; then
  if [ "$DRY_RUN" -eq 1 ]; then
    printf '\n[install] DRY-RUN — uninstall plan only; zero writes performed.\n'
    printf '  Would remove: %s/teamd\n' "$PREFIX"
    printf '  Would remove: %s/peers-relay\n' "$PREFIX"
    printf '  Would remove: %s/peers-reporter\n' "$PREFIX"
    exit 0
  fi
  confirm_uninstall
  rm -f "$PREFIX/teamd" "$PREFIX/peers-relay" "$PREFIX/peers-reporter"
  info "Removed peers-team binaries from $PREFIX (configuration and data were not touched)."
  exit 0
fi

if ! TARGET="$(detect_target)"; then
  die "Unsupported OS/architecture: $(uname -s 2>/dev/null || echo unknown)/$(uname -m 2>/dev/null || echo unknown). Supported targets: macos-aarch64, linux-aarch64, linux-x86_64."
fi

if [ -z "$VERSION" ] && [ "$VERSION_EXPLICIT" -eq 0 ]; then
  if ! VERSION="$(resolve_latest_version)"; then
    die "발행된 버전을 찾지 못했어요. --version으로 적어 주세요"
  fi
fi

[ -n "$VERSION" ] || die "Release tag must not be empty."
case "$VERSION" in
  *[!A-Za-z0-9._-]*)
    die "Invalid release tag '$VERSION' (allowed: A-Z a-z 0-9 . _ -)"
    ;;
esac

ASSET="peers-team-${VERSION}-${TARGET}.tar.gz"
BASE_URL="${RELEASES_URL}/download/${VERSION}"
DOWNLOAD_URL="${BASE_URL}/${ASSET}"
SUMS_URL="${BASE_URL}/SHA256SUMS.txt"

if [ "$DRY_RUN" -eq 1 ]; then
  print_plan "$TARGET" "$ASSET" "$DOWNLOAD_URL" "$SUMS_URL"
  exit 0
fi

TMP_DIR="$(mktemp -d 2>/dev/null || mktemp -d -t peers-team-install)"
STAGE_DIR=""
cleanup() {
  if [ -n "${STAGE_DIR:-}" ]; then
    rm -rf "$STAGE_DIR"
  fi
  if [ -n "${TMP_DIR:-}" ]; then
    rm -rf "$TMP_DIR"
  fi
}
trap cleanup EXIT HUP INT TERM

info "Downloading $ASSET"
(
  cd "$TMP_DIR"
  curl -fsSLo "$ASSET" "$DOWNLOAD_URL"
  curl -fsSLo SHA256SUMS.txt "$SUMS_URL"
)

EXPECTED_SUM="$(awk -v asset="$ASSET" '
  {
    name=$NF
    sub(/^\*/, "", name)
    sub(/^\.\//, "", name)
    if (name == asset) { print $1; exit }
  }
' "$TMP_DIR/SHA256SUMS.txt")"
[ -n "$EXPECTED_SUM" ] || die "SHA256SUMS.txt did not contain an entry for $ASSET"
ACTUAL_SUM="$(sha256_file "$TMP_DIR/$ASSET" | tr 'A-F' 'a-f')"
EXPECTED_SUM="$(printf '%s' "$EXPECTED_SUM" | tr 'A-F' 'a-f')"
[ "$ACTUAL_SUM" = "$EXPECTED_SUM" ] || die "Checksum mismatch for $ASSET (expected $EXPECTED_SUM, got $ACTUAL_SUM)"
info "Checksum verified: $ASSET"

tar -xzf "$TMP_DIR/$ASSET" -C "$TMP_DIR"
ARCHIVE_ROOT="$TMP_DIR/peers-team-${VERSION}-${TARGET}"
for bin in teamd peers-relay peers-reporter; do
  [ -f "$ARCHIVE_ROOT/$bin" ] || die "Archive is missing expected binary: $bin"
done

mkdir -p "$PREFIX"
STAGE_DIR="$PREFIX/.peers-team-staging.$$"
rm -rf "$STAGE_DIR"
mkdir -p "$STAGE_DIR"

for bin in teamd peers-relay peers-reporter; do
  if have install; then
    install -m 0755 "$ARCHIVE_ROOT/$bin" "$STAGE_DIR/$bin"
  else
    cp "$ARCHIVE_ROOT/$bin" "$STAGE_DIR/$bin"
    chmod 0755 "$STAGE_DIR/$bin"
  fi
done

# Smoke-check staged binaries inside $PREFIX (avoids /tmp noexec) before swapping.
for bin in teamd peers-relay peers-reporter; do
  if [ "$bin" = "peers-relay" ]; then
    flag="--version"
  else
    flag="--help"
  fi
  err_file="$TMP_DIR/${bin}.stderr"
  if "$STAGE_DIR/$bin" "$flag" >/dev/null 2>"$err_file"; then
    rc=0
  else
    rc=$?
  fi
  if [ "$rc" -ne 0 ]; then
    err_text="$(cat "$err_file" 2>/dev/null || true)"
    err_snippet="$(awk 'NR<=5 {print}' "$err_file" 2>/dev/null || true)"
    printf '[install] ERROR: Staged binary %s failed smoke check (%s %s exited %s).\n' "$bin" "$bin" "$flag" "$rc" >&2
    if [ -n "$err_snippet" ]; then
      printf '[install]   stderr: %s\n' "$err_snippet" >&2
    fi
    case "$err_text" in
      *GLIBC_*|*glibc*|*libc.so*)
        printf "[install]   This Linux system's GLIBC is older than required (GLIBC 2.34+ required, e.g. Ubuntu 22.04+, Debian 12+, RHEL/AlmaLinux 9+).\n" >&2
        if have ldd; then
          ldd_line="$(ldd --version 2>&1 | awk 'NR==1 {print}' || true)"
          if [ -n "$ldd_line" ]; then
            printf '[install]   Detected: %s\n' "$ldd_line" >&2
          fi
        fi
        printf '[install]   Next steps: upgrade to an OS with GLIBC 2.34+, or build from source with:\n' >&2
        printf '[install]     cargo build --release --locked\n' >&2
        ;;
      *)
        printf '[install]   The downloaded binary failed to start.\n' >&2
        printf '[install]   Check that OS/architecture (%s) matches this host, or check for Permission denied (e.g. a noexec mount on %s).\n' "$TARGET" "$PREFIX" >&2
        ;;
    esac
    printf '[install]   Existing binaries in %s were not modified.\n' "$PREFIX" >&2
    exit 1
  fi
done

for bin in teamd peers-relay peers-reporter; do
  mv -f "$STAGE_DIR/$bin" "$PREFIX/$bin"
done
rm -rf "$STAGE_DIR"
STAGE_DIR=""

printf '\n[install] peers-team %s installed successfully.\n' "$VERSION"
printf '  Install dir: %s\n' "$PREFIX"
printf '  Binaries:    teamd peers-relay peers-reporter\n'
if path_contains_prefix; then
  printf '  PATH:        already configured\n'
else
  printf '\nAdd the install directory to PATH for this shell with this opt-in one-liner:\n  %s\n' "$(path_snippet)"
fi
printf '\nNext steps:\n'
printf '  teamd --help\n'
printf '  peers-relay --help\n'
printf '  peers-reporter --help\n'
