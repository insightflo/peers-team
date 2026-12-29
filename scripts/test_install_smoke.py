#!/usr/bin/env python3
"""Integration tests for pre-swap execution smoke checks in scripts/install.sh.

Runs a local mock HTTP server implementing `/releases/download/<tag>/...`
asset + SHA256SUMS.txt endpoints and verifies that downloaded binaries are
staged and smoke-checked inside `$PREFIX` before replacing any existing ones.

Usage:
  python3 scripts/test_install_smoke.py
  python3 scripts/test_install_smoke.py --install-sh /path/to/install.sh
"""

from __future__ import annotations

import argparse
import hashlib
import http.server
import io
import os
import platform
import subprocess
import tarfile
import tempfile
import threading
import unittest
from pathlib import Path

BINARIES = ("teamd", "peers-relay", "peers-reporter")


def detect_target() -> str:
    system = platform.system()
    machine = platform.machine()
    if system == "Darwin" and machine in ("arm64", "aarch64"):
        return "macos-aarch64"
    if system == "Linux" and machine in ("x86_64", "amd64"):
        return "linux-x86_64"
    if system == "Linux" and machine in ("aarch64", "arm64"):
        return "linux-aarch64"
    raise RuntimeError(f"Unsupported host target: {system}/{machine}")


def build_bundle(tag: str, target: str, scripts: dict[str, str]) -> tuple[str, bytes, bytes]:
    asset = f"peers-team-{tag}-{target}.tar.gz"
    root = f"peers-team-{tag}-{target}"
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w:gz") as tf:
        for name in BINARIES:
            body = scripts[name].encode("utf-8")
            info = tarfile.TarInfo(name=f"{root}/{name}")
            info.size = len(body)
            info.mode = 0o755
            tf.addfile(info, io.BytesIO(body))
    tar_bytes = buf.getvalue()
    digest = hashlib.sha256(tar_bytes).hexdigest()
    sums_bytes = f"{digest}  {asset}\n".encode("utf-8")
    return asset, tar_bytes, sums_bytes


class MockReleasesServer:
    def __init__(self, target: str) -> None:
        self.target = target
        self.bundles: dict[str, tuple[str, bytes, bytes]] = {}
        self.requests: list[str] = []
        self._lock = threading.Lock()

        server_self = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_GET(self) -> None:  # noqa: N802
                with server_self._lock:
                    server_self.requests.append(self.path)
                    bundles = dict(server_self.bundles)

                if self.path.startswith("/releases/download/"):
                    rest = self.path.split("/releases/download/", 1)[1]
                    parts = rest.split("/", 1)
                    if len(parts) == 2 and parts[0] in bundles:
                        tag, filename = parts
                        asset, tar_bytes, sums_bytes = bundles[tag]
                        if filename == asset:
                            self.send_response(200)
                            self.send_header("Content-Type", "application/gzip")
                            self.send_header("Content-Length", str(len(tar_bytes)))
                            self.end_headers()
                            self.wfile.write(tar_bytes)
                            return
                        if filename == "SHA256SUMS.txt":
                            self.send_response(200)
                            self.send_header("Content-Type", "text/plain")
                            self.send_header("Content-Length", str(len(sums_bytes)))
                            self.end_headers()
                            self.wfile.write(sums_bytes)
                            return

                self.send_response(404)
                self.end_headers()

            def log_message(self, format: str, *args: object) -> None:
                return

        self.httpd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.port = self.httpd.server_address[1]
        self.releases_url = f"http://127.0.0.1:{self.port}/releases"
        self.thread = threading.Thread(target=self.httpd.serve_forever, daemon=True)

    def set_bundle(self, tag: str, scripts: dict[str, str]) -> None:
        with self._lock:
            self.bundles[tag] = build_bundle(tag, self.target, scripts)

    def reset_requests(self) -> None:
        with self._lock:
            self.requests.clear()

    def get_requests(self) -> list[str]:
        with self._lock:
            return list(self.requests)

    def __enter__(self) -> "MockReleasesServer":
        self.thread.start()
        return self

    def __exit__(self, *args: object) -> None:
        self.httpd.shutdown()
        self.httpd.server_close()
        self.thread.join(timeout=5)


def ok_script(name: str, record: bool = False) -> str:
    lines = ["#!/usr/bin/env sh"]
    if record:
        lines.append('if [ -n "${SMOKE_RECORD:-}" ]; then printf "%s %s\\n" "$0" "$*" >> "$SMOKE_RECORD"; fi')
    lines.append(f'echo "{name} ok"')
    lines.append("exit 0")
    return "\n".join(lines) + "\n"


def populate_sentinels(prefix: Path) -> dict[str, bytes]:
    prefix.mkdir(parents=True, exist_ok=True)
    sentinels: dict[str, bytes] = {}
    for name in BINARIES:
        content = f"#!/usr/bin/env sh\n# sentinel-{name}-original\necho sentinel-{name}\n".encode("utf-8")
        path = prefix / name
        path.write_bytes(content)
        path.chmod(0o755)
        sentinels[name] = content
    return sentinels


def leftover_staging_dirs(directory: Path) -> list[str]:
    if not directory.exists():
        return []
    return [p.name for p in directory.iterdir() if p.name.startswith(".peers-team-staging.")]


def make_test_case(install_sh: Path) -> type[unittest.TestCase]:
    class InstallSmokeTests(unittest.TestCase):
        target: str
        server: MockReleasesServer

        @classmethod
        def setUpClass(cls) -> None:
            cls.target = detect_target()
            cls.server = MockReleasesServer(cls.target)
            cls.server.__enter__()

        @classmethod
        def tearDownClass(cls) -> None:
            cls.server.__exit__(None, None, None)

        def setUp(self) -> None:
            self.server.reset_requests()

        def run_install(
            self,
            args: list[str],
            tmpdir: Path,
            extra_env: dict[str, str] | None = None,
        ) -> subprocess.CompletedProcess[str]:
            env = dict(os.environ)
            env.pop("PEERS_TEAM_VERSION", None)
            env["PEERS_TEAM_RELEASES_URL"] = self.server.releases_url
            env["TMPDIR"] = str(tmpdir)
            if extra_env:
                env.update(extra_env)
            return subprocess.run(
                ["sh", str(install_sh), *args],
                env=env,
                text=True,
                capture_output=True,
                timeout=30,
            )

        def test_01_working_binaries_install_and_clean_staging(self) -> None:
            scripts = {name: ok_script(name) for name in BINARIES}
            self.server.set_bundle("v0.2.6", scripts)

            with tempfile.TemporaryDirectory() as work_str:
                work = Path(work_str)
                prefix = work / "prefix"
                tmpdir = work / "tmp"
                tmpdir.mkdir()

                proc = self.run_install(["--version", "v0.2.6", "--prefix", str(prefix)], tmpdir)
                self.assertEqual(proc.returncode, 0, msg=f"stdout:\n{proc.stdout}\nstderr:\n{proc.stderr}")
                self.assertIn("peers-team v0.2.6 installed successfully.", proc.stdout)

                for name in BINARIES:
                    path = prefix / name
                    self.assertTrue(path.is_file(), msg=f"missing installed binary {name}")
                    out = subprocess.check_output([str(path)], text=True).strip()
                    self.assertEqual(out, f"{name} ok")

                self.assertEqual(leftover_staging_dirs(prefix), [])
                self.assertEqual(list(tmpdir.iterdir()), [])

        def test_02_generic_failure_preserves_existing_binaries(self) -> None:
            scripts = {name: ok_script(name) for name in BINARIES}
            scripts["teamd"] = (
                "#!/usr/bin/env sh\n"
                "echo 'teamd: fatal startup error' >&2\n"
                "exit 127\n"
            )
            self.server.set_bundle("v0.2.6", scripts)

            with tempfile.TemporaryDirectory() as work_str:
                work = Path(work_str)
                prefix = work / "prefix"
                tmpdir = work / "tmp"
                tmpdir.mkdir()
                sentinels = populate_sentinels(prefix)

                proc = self.run_install(["--version", "v0.2.6", "--prefix", str(prefix)], tmpdir)
                self.assertNotEqual(proc.returncode, 0, msg="expected non-zero exit on smoke failure")
                self.assertNotIn("installed successfully", proc.stdout)
                self.assertIn("teamd", proc.stderr)
                self.assertIn("127", proc.stderr)
                self.assertIn("teamd: fatal startup error", proc.stderr)
                self.assertIn("noexec", proc.stderr)

                for name, expected in sentinels.items():
                    self.assertEqual((prefix / name).read_bytes(), expected, msg=f"{name} was modified!")

                self.assertEqual(leftover_staging_dirs(prefix), [])
                self.assertEqual(list(tmpdir.iterdir()), [])

        def test_03_glibc_failure_prints_guidance_and_preserves_existing(self) -> None:
            scripts = {name: ok_script(name) for name in BINARIES}
            scripts["teamd"] = (
                "#!/usr/bin/env sh\n"
                "echo \"teamd: /lib64/libc.so.6: version 'GLIBC_2.39' not found\" >&2\n"
                "exit 1\n"
            )
            self.server.set_bundle("v0.2.6", scripts)

            with tempfile.TemporaryDirectory() as work_str:
                work = Path(work_str)
                prefix = work / "prefix"
                tmpdir = work / "tmp"
                tmpdir.mkdir()
                sentinels = populate_sentinels(prefix)

                proc = self.run_install(["--version", "v0.2.6", "--prefix", str(prefix)], tmpdir)
                self.assertNotEqual(proc.returncode, 0, msg="expected non-zero exit on GLIBC failure")
                self.assertNotIn("installed successfully", proc.stdout)
                self.assertIn("GLIBC_2.39", proc.stderr)
                self.assertIn("GLIBC 2.34+", proc.stderr)
                self.assertIn("cargo build --release --locked", proc.stderr)

                for name, expected in sentinels.items():
                    self.assertEqual((prefix / name).read_bytes(), expected, msg=f"{name} was modified!")

                self.assertEqual(leftover_staging_dirs(prefix), [])
                self.assertEqual(list(tmpdir.iterdir()), [])

        def test_04_dry_run_zero_writes_and_zero_http_requests(self) -> None:
            with tempfile.TemporaryDirectory() as work_str:
                work = Path(work_str)
                prefix = work / "prefix"
                tmpdir = work / "tmp"
                tmpdir.mkdir()

                proc = self.run_install(["--dry-run", "--version", "v0.2.6", "--prefix", str(prefix)], tmpdir)
                self.assertEqual(proc.returncode, 0, msg=f"stdout:\n{proc.stdout}\nstderr:\n{proc.stderr}")
                self.assertIn("DRY-RUN", proc.stdout)
                self.assertFalse(prefix.exists(), msg="--dry-run must not create $PREFIX")
                self.assertEqual(self.server.get_requests(), [], msg="--dry-run must perform zero HTTP requests")
                self.assertEqual(list(tmpdir.iterdir()), [])

        def test_05_staging_executes_inside_prefix_not_tmpdir(self) -> None:
            scripts = {name: ok_script(name, record=True) for name in BINARIES}
            self.server.set_bundle("v0.2.6", scripts)

            with tempfile.TemporaryDirectory() as work_str:
                work = Path(work_str)
                prefix = work / "prefix"
                tmpdir = work / "tmp"
                tmpdir.mkdir()
                record_file = work / "smoke_calls.txt"

                proc = self.run_install(
                    ["--version", "v0.2.6", "--prefix", str(prefix)],
                    tmpdir,
                    extra_env={"SMOKE_RECORD": str(record_file)},
                )
                self.assertEqual(proc.returncode, 0, msg=f"stdout:\n{proc.stdout}\nstderr:\n{proc.stderr}")
                self.assertTrue(record_file.is_file(), msg="expected smoke checks to execute all 3 binaries")

                lines = [line.strip() for line in record_file.read_text(encoding="utf-8").splitlines() if line.strip()]
                expected_flags = {
                    "teamd": "--help",
                    "peers-relay": "--version",
                    "peers-reporter": "--help",
                }
                seen: dict[str, str] = {}
                for line in lines:
                    exe_path, flag = line.split(" ", 1)
                    name = Path(exe_path).name
                    self.assertTrue(
                        exe_path.startswith(f"{prefix}/.peers-team-staging."),
                        msg=f"binary ran outside prefix staging dir: {exe_path}",
                    )
                    self.assertFalse(
                        exe_path.startswith(str(tmpdir)),
                        msg=f"binary unexpectedly ran from TMPDIR: {exe_path}",
                    )
                    seen[name] = flag

                self.assertEqual(seen, expected_flags)
                self.assertEqual(leftover_staging_dirs(prefix), [])
                self.assertEqual(list(tmpdir.iterdir()), [])

        def test_06_secondary_binary_failure_preserves_all_existing(self) -> None:
            for failing_bin, fail_flag in (("peers-relay", "--version"), ("peers-reporter", "--help")):
                with self.subTest(failing=failing_bin), tempfile.TemporaryDirectory() as work_str:
                    scripts = {name: ok_script(name) for name in BINARIES}
                    scripts[failing_bin] = (
                        "#!/usr/bin/env sh\n"
                        f'echo "{failing_bin} failed on $*" >&2\n'
                        "exit 2\n"
                    )
                    self.server.set_bundle("v0.2.6", scripts)

                    work = Path(work_str)
                    prefix = work / "prefix"
                    tmpdir = work / "tmp"
                    tmpdir.mkdir()
                    sentinels = populate_sentinels(prefix)

                    proc = self.run_install(["--version", "v0.2.6", "--prefix", str(prefix)], tmpdir)
                    self.assertNotEqual(proc.returncode, 0)
                    self.assertNotIn("installed successfully", proc.stdout)
                    self.assertIn(f"{failing_bin} failed on {fail_flag}", proc.stderr)
                    for name, expected in sentinels.items():
                        self.assertEqual((prefix / name).read_bytes(), expected)
                    self.assertEqual(leftover_staging_dirs(prefix), [])
                    self.assertEqual(list(tmpdir.iterdir()), [])

    return InstallSmokeTests


def main() -> int:
    repo_scripts = Path(__file__).resolve().parent
    parser = argparse.ArgumentParser()
    parser.add_argument("--install-sh", type=Path, default=repo_scripts / "install.sh")
    args, _ = parser.parse_known_args()

    suite = unittest.defaultTestLoader.loadTestsFromTestCase(make_test_case(args.install_sh))
    result = unittest.TextTestRunner(verbosity=2).run(suite)
    return 0 if result.wasSuccessful() else 1


if __name__ == "__main__":
    raise SystemExit(main())
