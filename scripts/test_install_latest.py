#!/usr/bin/env python3
"""Integration and contract tests for published-only version resolution in install.sh / install.ps1.

Runs a local mock HTTP server implementing GitHub's `/releases/latest` redirect
and `/releases/download/<tag>/...` asset + SHA256SUMS.txt endpoints.

Usage:
  python3 scripts/test_install_latest.py
  python3 scripts/test_install_latest.py --install-sh /path/to/install.sh --install-ps1 /path/to/install.ps1
"""

from __future__ import annotations

import argparse
import hashlib
import http.server
import io
import os
import platform
import re
import shutil
import socket
import subprocess
import sys
import tarfile
import tempfile
import threading
import unittest
from pathlib import Path

EXPECTED_SH_ERROR = "발행된 버전을 찾지 못했어요. --version으로 적어 주세요"
EXPECTED_PS1_ERROR = "발행된 버전을 찾지 못했어요. -Version으로 적어 주세요"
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


def build_release_bundle(tag: str, target: str, corrupt_checksum: bool = False) -> tuple[str, bytes, bytes]:
    asset = f"peers-team-{tag}-{target}.tar.gz"
    root = f"peers-team-{tag}-{target}"
    buf = io.BytesIO()
    with tarfile.open(fileobj=buf, mode="w:gz") as tf:
        for name in BINARIES:
            payload = f"#!/usr/bin/env sh\necho '{name} {tag}'\n".encode("utf-8")
            info = tarfile.TarInfo(name=f"{root}/{name}")
            info.size = len(payload)
            info.mode = 0o755
            tf.addfile(info, io.BytesIO(payload))
    tar_bytes = buf.getvalue()
    digest = hashlib.sha256(tar_bytes).hexdigest()
    if corrupt_checksum:
        digest = ("0" if digest[0] != "0" else "1") + digest[1:]
    sums_bytes = f"{digest}  {asset}\n".encode("utf-8")
    return asset, tar_bytes, sums_bytes


class MockReleasesServer:
    def __init__(self, target: str) -> None:
        self.target = target
        self.latest_mode = "redirect"  # redirect | 404 | 200 | non_tag | tag_404
        self.latest_tag = "v0.2.4"
        self.corrupt_checksum = False
        self.bundles: dict[str, tuple[str, bytes, bytes]] = {}
        self.requests: list[str] = []
        self._lock = threading.Lock()

        server_self = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def do_GET(self) -> None:  # noqa: N802
                with server_self._lock:
                    server_self.requests.append(self.path)
                    mode = server_self.latest_mode
                    latest_tag = server_self.latest_tag
                    bundles = dict(server_self.bundles)
                    corrupt = server_self.corrupt_checksum

                if self.path == "/releases/latest":
                    if mode == "404":
                        self.send_response(404)
                        self.end_headers()
                        return
                    if mode == "200":
                        self.send_response(200)
                        self.end_headers()
                        self.wfile.write(b"not a redirect")
                        return
                    if mode == "non_tag":
                        self.send_response(302)
                        self.send_header("Location", "/releases")
                        self.end_headers()
                        return
                    self.send_response(302)
                    self.send_header("Location", f"/releases/tag/{latest_tag}")
                    self.end_headers()
                    return

                if self.path == "/releases":
                    self.send_response(200)
                    self.end_headers()
                    self.wfile.write(b"no releases")
                    return

                if self.path.startswith("/releases/tag/"):
                    tag = self.path.split("/releases/tag/", 1)[1].strip("/")
                    if mode == "tag_404" or tag != latest_tag:
                        self.send_response(404)
                        self.end_headers()
                        return
                    self.send_response(200)
                    self.end_headers()
                    self.wfile.write(f"release {tag}".encode("utf-8"))
                    return

                if self.path.startswith("/releases/download/"):
                    rest = self.path.split("/releases/download/", 1)[1]
                    parts = rest.split("/", 1)
                    if len(parts) != 2:
                        self.send_response(404)
                        self.end_headers()
                        return
                    tag, filename = parts
                    if tag not in bundles:
                        self.send_response(404)
                        self.end_headers()
                        return
                    asset, tar_bytes, sums_bytes = bundles[tag]
                    if filename == asset:
                        self.send_response(200)
                        self.send_header("Content-Type", "application/gzip")
                        self.send_header("Content-Length", str(len(tar_bytes)))
                        self.end_headers()
                        self.wfile.write(tar_bytes)
                        return
                    if filename == "SHA256SUMS.txt":
                        body = sums_bytes
                        if corrupt:
                            asset_name, tb, _ = bundles[tag]
                            _, _, body = build_release_bundle(tag, server_self.target, corrupt_checksum=True)
                            assert asset_name == filename or len(tb) > 0
                        self.send_response(200)
                        self.send_header("Content-Type", "text/plain")
                        self.send_header("Content-Length", str(len(body)))
                        self.end_headers()
                        self.wfile.write(body)
                        return

                self.send_response(404)
                self.end_headers()

            def log_message(self, format: str, *args: object) -> None:
                return

        self.httpd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.port = self.httpd.server_address[1]
        self.releases_url = f"http://127.0.0.1:{self.port}/releases"
        self.thread = threading.Thread(target=self.httpd.serve_forever, daemon=True)

    def add_release(self, tag: str) -> None:
        self.bundles[tag] = build_release_bundle(tag, self.target)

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


def closed_local_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def make_test_case(install_sh: Path, install_ps1: Path) -> type[unittest.TestCase]:
    class InstallLatestTests(unittest.TestCase):
        target: str
        server: MockReleasesServer

        @classmethod
        def setUpClass(cls) -> None:
            cls.target = detect_target()
            cls.server = MockReleasesServer(cls.target)
            cls.server.add_release("v0.2.4")
            cls.server.add_release("v0.2.3")
            cls.server.__enter__()

        @classmethod
        def tearDownClass(cls) -> None:
            cls.server.__exit__(None, None, None)

        def setUp(self) -> None:
            self.server.latest_mode = "redirect"
            self.server.latest_tag = "v0.2.4"
            self.server.corrupt_checksum = False
            self.server.reset_requests()

        def run_install(
            self,
            args: list[str],
            env_overrides: dict[str, str | None],
            cwd: Path,
            tmpdir: Path,
        ) -> subprocess.CompletedProcess[str]:
            env = dict(os.environ)
            env.pop("PEERS_TEAM_VERSION", None)
            env["PEERS_TEAM_RELEASES_URL"] = self.server.releases_url
            env["TMPDIR"] = str(tmpdir)
            for k, v in env_overrides.items():
                if v is None:
                    env.pop(k, None)
                else:
                    env[k] = v
            return subprocess.run(
                ["sh", str(install_sh), *args],
                cwd=str(cwd),
                env=env,
                text=True,
                capture_output=True,
                timeout=30,
            )

        def test_01_latest_redirect_installs_published_version_not_bumped_cargo(self) -> None:
            with tempfile.TemporaryDirectory() as work_str:
                work = Path(work_str)
                prefix = work / "prefix"
                tmpdir = work / "tmp"
                tmpdir.mkdir()
                (work / "Cargo.toml").write_text('[workspace.package]\nversion = "0.2.5"\n', encoding="utf-8")

                proc = self.run_install(["--prefix", str(prefix)], {}, work, tmpdir)
                self.assertEqual(proc.returncode, 0, msg=f"stdout:\n{proc.stdout}\nstderr:\n{proc.stderr}")

                reqs = self.server.get_requests()
                self.assertIn("/releases/latest", reqs)
                self.assertTrue(any(r.startswith("/releases/download/v0.2.4/") for r in reqs), msg=f"reqs={reqs}")
                self.assertFalse(any("/v0.2.5/" in r for r in reqs), msg=f"unexpected v0.2.5 request in {reqs}")

                for name in BINARIES:
                    out = subprocess.check_output([str(prefix / name)], text=True).strip()
                    self.assertEqual(out, f"{name} v0.2.4")
                self.assertEqual(list(tmpdir.iterdir()), [], "leftover temp files found")

        def test_02_explicit_version_flag_and_env(self) -> None:
            for label, args, extra_env in [
                ("flag", ["--version", "v0.2.3"], {}),
                ("env", [], {"PEERS_TEAM_VERSION": "v0.2.3"}),
            ]:
                with self.subTest(mode=label), tempfile.TemporaryDirectory() as work_str:
                    self.server.reset_requests()
                    work = Path(work_str)
                    prefix = work / "prefix"
                    tmpdir = work / "tmp"
                    tmpdir.mkdir()

                    proc = self.run_install([*args, "--prefix", str(prefix)], extra_env, work, tmpdir)
                    self.assertEqual(proc.returncode, 0, msg=f"stdout:\n{proc.stdout}\nstderr:\n{proc.stderr}")

                    reqs = self.server.get_requests()
                    self.assertNotIn("/releases/latest", reqs, msg=f"explicit {label} must not query /releases/latest")
                    self.assertTrue(any(r.startswith("/releases/download/v0.2.3/") for r in reqs), msg=f"reqs={reqs}")

                    out = subprocess.check_output([str(prefix / "teamd")], text=True).strip()
                    self.assertEqual(out, "teamd v0.2.3")
                    self.assertEqual(list(tmpdir.iterdir()), [], "leftover temp files found")

        def test_03_latest_resolution_failures_exit_nonzero_and_leave_zero_files(self) -> None:
            dead_url = f"http://127.0.0.1:{closed_local_port()}/releases"
            cases = [
                ("http_404", "404", self.server.releases_url),
                ("no_redirect_200", "200", self.server.releases_url),
                ("non_tag_redirect", "non_tag", self.server.releases_url),
                ("tag_page_404", "tag_404", self.server.releases_url),
                ("network_error", "redirect", dead_url),
            ]
            for name, mode, releases_url in cases:
                with self.subTest(case=name), tempfile.TemporaryDirectory() as work_str:
                    self.server.latest_mode = mode
                    work = Path(work_str)
                    prefix = work / "prefix"
                    tmpdir = work / "tmp"
                    tmpdir.mkdir()

                    proc = self.run_install(
                        ["--prefix", str(prefix)],
                        {"PEERS_TEAM_RELEASES_URL": releases_url},
                        work,
                        tmpdir,
                    )
                    self.assertNotEqual(proc.returncode, 0, msg=f"{name} unexpectedly succeeded")
                    self.assertIn(EXPECTED_SH_ERROR, proc.stderr, msg=f"{name} stderr:\n{proc.stderr}")
                    self.assertFalse(prefix.exists(), msg=f"{name} created install prefix {prefix}")
                    self.assertEqual(list(tmpdir.iterdir()), [], msg=f"{name} left temp files in {tmpdir}")

        def test_04_checksum_mismatch_rejected(self) -> None:
            self.server.corrupt_checksum = True
            with tempfile.TemporaryDirectory() as work_str:
                work = Path(work_str)
                prefix = work / "prefix"
                tmpdir = work / "tmp"
                tmpdir.mkdir()

                proc = self.run_install(["--prefix", str(prefix)], {}, work, tmpdir)
                self.assertNotEqual(proc.returncode, 0)
                self.assertIn("Checksum mismatch", proc.stderr)
                self.assertFalse(prefix.exists())
                self.assertEqual(list(tmpdir.iterdir()), [])

        def test_05_uninstall_works_offline(self) -> None:
            dead_url = f"http://127.0.0.1:{closed_local_port()}/releases"
            with tempfile.TemporaryDirectory() as work_str:
                work = Path(work_str)
                prefix = work / "prefix"
                tmpdir = work / "tmp"
                tmpdir.mkdir()
                prefix.mkdir()
                for name in BINARIES:
                    (prefix / name).write_text("stub", encoding="utf-8")

                proc = self.run_install(
                    ["--uninstall", "--yes", "--prefix", str(prefix)],
                    {"PEERS_TEAM_RELEASES_URL": dead_url},
                    work,
                    tmpdir,
                )
                self.assertEqual(proc.returncode, 0, msg=proc.stderr)
                self.assertEqual(list(prefix.iterdir()), [])
                self.assertEqual(list(tmpdir.iterdir()), [])

        def test_06_no_hardcoded_version_defaults(self) -> None:
            sh_text = install_sh.read_text(encoding="utf-8")
            ps1_text = install_ps1.read_text(encoding="ascii")

            self.assertIsNone(
                re.search(r"^\s*VERSION=.*v\d+\.\d+\.\d+", sh_text, flags=re.MULTILINE),
                "install.sh must not hardcode a vX.Y.Z VERSION= default",
            )
            self.assertIsNone(
                re.search(r"^\s*(\[string\]\s*)?\$Version\s*=.*v\d+\.\d+\.\d+", ps1_text, flags=re.MULTILINE),
                "install.ps1 must not hardcode a vX.Y.Z $Version = default",
            )

        def test_07_install_ps1_contract(self) -> None:
            raw = install_ps1.read_bytes()
            self.assertFalse(raw.startswith(b"\xef\xbb\xbf"), "install.ps1 must not start with UTF-8 BOM (breaks PS 5.1 irm | iex)")
            non_ascii = [(i, b) for i, b in enumerate(raw) if b >= 128]
            self.assertEqual(non_ascii, [], f"install.ps1 must be pure 7-bit ASCII; found non-ASCII bytes: {non_ascii[:10]}")
            text = raw.decode("ascii")
            self.assertIn("[string]$Version = '',", text)
            self.assertIn("PEERS_TEAM_RELEASES_URL", text)
            self.assertIn("PEERS_TEAM_VERSION", text)
            self.assertIn("AllowAutoRedirect = $false", text)
            self.assertIn("/releases/tag/", text)
            self.assertIn("function ConvertFrom-CodePoints([int[]]$CodePoints)", text)
            blocks = re.findall(r"ConvertFrom-CodePoints\s+@\(\s*([0-9A-Fa-fxX,\s]+)\s*\)", text)
            self.assertEqual(len(blocks), 2, f"expected 2 ConvertFrom-CodePoints blocks for error message, found {len(blocks)}")
            decoded_parts = [
                "".join(chr(int(tok, 16)) for tok in re.findall(r"0x[0-9A-Fa-f]+", block))
                for block in blocks
            ]
            self.assertIn("throw ($errPrefix + '-Version' + $errSuffix)", text)
            self.assertEqual(decoded_parts[0] + "-Version" + decoded_parts[1], EXPECTED_PS1_ERROR)
            self.assertIn("Get-FileHash -LiteralPath $zipPath -Algorithm SHA256", text)
            if shutil.which("pwsh"):
                check = subprocess.run(
                    [
                        "pwsh",
                        "-NoProfile",
                        "-Command",
                        f"$tokens = $null; $errors = $null; [void][System.Management.Automation.Language.Parser]::ParseFile('{install_ps1}', [ref]$tokens, [ref]$errors); if ($errors) {{ $errors | ForEach-Object {{ Write-Error $_ }}; exit 1 }}",
                    ],
                    text=True,
                    capture_output=True,
                    timeout=30,
                )
                self.assertEqual(check.returncode, 0, msg=check.stderr)

    return InstallLatestTests


def main() -> int:
    repo_scripts = Path(__file__).resolve().parent
    parser = argparse.ArgumentParser()
    parser.add_argument("--install-sh", type=Path, default=repo_scripts / "install.sh")
    parser.add_argument("--install-ps1", type=Path, default=repo_scripts / "install.ps1")
    args, remaining = parser.parse_known_args()

    if not shutil.which("pwsh"):
        print("[note] pwsh not installed: install.ps1 tested via static contract check only", file=sys.stderr)

    suite = unittest.defaultTestLoader.loadTestsFromTestCase(make_test_case(args.install_sh, args.install_ps1))
    result = unittest.TextTestRunner(verbosity=2).run(suite)
    return 0 if result.wasSuccessful() else 1


if __name__ == "__main__":
    raise SystemExit(main())
