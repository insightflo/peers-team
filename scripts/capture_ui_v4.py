#!/usr/bin/env python3
"""Playwright UI v4 visual & JS-error audit script for peers-team console.

Captures screenshots of every tab and key sub-view at 1440x900 using Google Chrome,
checks for horizontal page overflow and console/page errors, and prints a JSON
audit report to stdout.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import sys
import tempfile
import time
from pathlib import Path
from typing import Any

CHROME_EXECUTABLE = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"


def _prune_chrome_code_sign_clones(pre_existing: set[str]) -> None:
    clone_dir = Path(tempfile.gettempdir()).parent / "X" / "com.google.Chrome.code_sign_clone"
    if not clone_dir.is_dir():
        return
    for entry in clone_dir.iterdir():
        if not entry.name.startswith("code_sign_clone.") or entry.name in pre_existing:
            continue
        try:
            shutil.rmtree(entry, ignore_errors=True)
        except OSError:
            pass


def click_if_present(page: Any, selectors: list[str], wait_ms: int = 250) -> str | None:
    for sel in selectors:
        loc = page.locator(sel)
        if loc.count() > 0:
            loc.first.click()
            page.wait_for_timeout(wait_ms)
            return sel
    return None


def open_inspector_all_view(
    page: Any, list_kind: str, label_text: str, wait_ms: int = 300
) -> bool:
    """Open Areas/PR all-view from Home -> project card -> inspector button."""
    click_if_present(page, ['.folder-tab[data-tab="portfolio"]', '[data-tab="portfolio"]'], 250)
    card_clicked = click_if_present(
        page,
        ['#mainView .pf-card .pf-title', '#mainView .pf-card', '#mainView [data-project-id]'],
        250,
    )
    if not card_clicked:
        return False
    btn_clicked = click_if_present(
        page,
        [
            f'#rightInspector button[data-list="{list_kind}"]',
            f'#rightInspector button:has-text("{label_text}")',
            f'button[data-list="{list_kind}"]',
            f'button:has-text("{label_text}")',
        ],
        wait_ms,
    )
    return btn_clicked is not None


def audit_nav_contracts(page: Any) -> tuple[dict[str, Any], list[str]]:
    """Audit v0.2.8 5-tab top bar and removal of legacy #iconRail / #opsToolsMenu."""
    info = page.evaluate(
        """() => {
          const tabs = Array.from(document.querySelectorAll('#folderTabs .folder-tab')).map((el) => {
            const clone = el.cloneNode(true);
            clone.querySelectorAll('.ft-badge, .ft-num, .sr-only').forEach((n) => n.remove());
            return (clone.textContent || '').replace(/\\s+/g, ' ').trim();
          });
          return {
            tabs,
            hasIconRail: Boolean(document.getElementById('iconRail')),
            hasOpsToolsMenu: Boolean(document.getElementById('opsToolsMenu')),
            hasMobMoreTab: document.querySelectorAll('[data-mob-more-tab]').length > 0,
          };
        }"""
    )
    failures: list[str] = []
    expected_tabs = ["홈", "목표·일정", "할일", "결정", "팀"]
    if info["tabs"] != expected_tabs:
        failures.append(f"Expected 5-tab top bar {expected_tabs}, got {info['tabs']}")
    if info["hasIconRail"]:
        failures.append("Removed legacy #iconRail is still present")
    if info["hasOpsToolsMenu"]:
        failures.append("Removed legacy #opsToolsMenu is still present")
    if info["hasMobMoreTab"]:
        failures.append("Removed legacy [data-mob-more-tab] is still present")
    return info, failures


def audit_decisions_modes(page: Any) -> tuple[dict[str, Any], list[str]]:
    """Audit v0.2.8 Decisions view exposes strictly 2 modes: 확인할 일 / 대화."""
    info = page.evaluate(
        """() => {
          const btns = Array.from(document.querySelectorAll('#threadModeSwitch button[data-thmode]'));
          return {
            modes: btns.map((b) => b.dataset.thmode || ''),
            labels: btns.map((b) => {
              const clone = b.cloneNode(true);
              clone.querySelectorAll('.mob-seg-cnt, .badge, .sr-only').forEach((n) => n.remove());
              return (clone.textContent || '').replace(/\\s+/g, ' ').trim();
            }),
            legacyCount: document.querySelectorAll('[data-thmode="lanes"], [data-thmode="quadrant"], [data-thmode="table"]').length,
          };
        }"""
    )
    failures: list[str] = []
    if info["modes"] != ["inbox", "room"] or info["labels"] != ["확인할 일", "대화"]:
        failures.append(
            f"Expected Decisions 2-view [확인할 일(inbox), 대화(room)], got modes={info['modes']} labels={info['labels']}"
        )
    if info["legacyCount"] > 0:
        failures.append(
            f"Removed legacy decision modes (lanes/quadrant/table) found: {info['legacyCount']}"
        )
    return info, failures


def capture_view(
    page: Any,
    out_dir: Path,
    filename: str,
    overflow_checks: list[dict[str, Any]],
    screenshots: list[str],
) -> None:
    path = out_dir / filename
    page.screenshot(path=str(path), full_page=False)
    dims = page.evaluate(
        "() => ({ scrollWidth: document.documentElement.scrollWidth, innerWidth: window.innerWidth })"
    )
    overflow = dims["scrollWidth"] > dims["innerWidth"] + 4
    overflow_checks.append(
        {
            "view": filename,
            "scrollWidth": dims["scrollWidth"],
            "innerWidth": dims["innerWidth"],
            "ok": not overflow,
        }
    )
    screenshots.append(str(path))


def run_audit(url: str, out_dir: Path) -> int:
    try:
        from playwright.sync_api import sync_playwright
    except ImportError as exc:
        print(
            json.dumps(
                {
                    "ok": False,
                    "error": f"playwright is not installed: {exc}",
                },
                ensure_ascii=False,
            )
        )
        return 2

    out_dir.mkdir(parents=True, exist_ok=True)
    page_errors: list[str] = []
    console_errors: list[str] = []
    screenshots: list[str] = []
    overflow_checks: list[dict[str, Any]] = []
    nav_checks: dict[str, Any] = {}
    nav_failures: list[str] = []

    clone_dir = Path(tempfile.gettempdir()).parent / "X" / "com.google.Chrome.code_sign_clone"
    pre_existing = (
        {p.name for p in clone_dir.iterdir() if p.name.startswith("code_sign_clone.")}
        if clone_dir.is_dir()
        else set()
    )

    try:
        with sync_playwright() as p:
            browser = p.chromium.launch(
                executable_path=CHROME_EXECUTABLE,
                headless=True,
            )
            context = browser.new_context(viewport={"width": 1440, "height": 900})
            page = context.new_page()

            page.on("pageerror", lambda err: page_errors.append(str(err)))
            page.on(
                "console",
                lambda msg: console_errors.append(msg.text) if msg.type == "error" else None,
            )

            try:
                page.goto(url, wait_until="domcontentloaded", timeout=15000)
                page.wait_for_timeout(800)

                nav_info, n_fail = audit_nav_contracts(page)
                nav_checks["top_nav"] = nav_info
                nav_failures.extend(n_fail)

                # 0. Home (홈 / portfolio)
                click_if_present(page, ['.folder-tab[data-tab="portfolio"]', '[data-tab="portfolio"]'])
                capture_view(page, out_dir, "00-home.png", overflow_checks, screenshots)

                # 1. Goals & Schedule (목표·일정 / WBS Gantt & Calendar)
                click_if_present(page, ['.folder-tab[data-tab="wbs"]', '[data-tab="wbs"]'])
                click_if_present(page, ['button[data-wbsmode="gantt"]'])
                capture_view(page, out_dir, "01a-wbs-gantt.png", overflow_checks, screenshots)
                click_if_present(page, ['button[data-wbsmode="calendar"]'])
                capture_view(page, out_dir, "01b-calendar.png", overflow_checks, screenshots)

                # 2. Tasks (할일 / Kanban & Swimlane)
                click_if_present(page, ['.folder-tab[data-tab="tasks"]', '[data-tab="tasks"]'])
                click_if_present(page, ['button[data-tmode="kanban"]'])
                capture_view(page, out_dir, "02a-kanban.png", overflow_checks, screenshots)
                click_if_present(page, ['button[data-tmode="matrix"]'])
                capture_view(page, out_dir, "02b-swimlane.png", overflow_checks, screenshots)

                # 3. Areas all-view (opened via Home -> project card -> inspector "영역 모두 보기")
                areas_opened = open_inspector_all_view(page, "area", "영역 모두 보기")
                nav_checks["areas_all_view_opened"] = areas_opened
                if areas_opened:
                    click_if_present(page, ['button[data-amode="map"]'])
                    capture_view(page, out_dir, "03a-areas-graph.png", overflow_checks, screenshots)
                    click_if_present(
                        page,
                        [
                            'button[data-amode="baalda"]',
                            'button:has-text("권한")',
                            'button[data-amode="table"]',
                        ],
                    )
                    capture_view(page, out_dir, "03b-baalda-access.png", overflow_checks, screenshots)
                else:
                    nav_failures.append('Could not open "영역 모두 보기" via inspector')

                # 4. PR all-view (opened via Home -> project card -> inspector "PR 모두 보기")
                prs_opened = open_inspector_all_view(page, "pr", "PR 모두 보기")
                nav_checks["pr_all_view_opened"] = prs_opened
                if prs_opened:
                    capture_view(page, out_dir, "04-inflight.png", overflow_checks, screenshots)
                else:
                    nav_failures.append('Could not open "PR 모두 보기" via inspector')

                # 5. Decisions (결정): 2-view mode switch (확인할 일 / 대화) + Feed inspector
                click_if_present(page, ['.folder-tab[data-tab="threads"]', '[data-tab="threads"]'])
                dec_info, d_fail = audit_decisions_modes(page)
                nav_checks["decisions_modes"] = dec_info
                nav_failures.extend(d_fail)
                click_if_present(page, ['#threadModeSwitch button[data-thmode="inbox"]'])
                capture_view(page, out_dir, "05a-decisions-inbox.png", overflow_checks, screenshots)
                click_if_present(page, ['#threadModeSwitch button[data-thmode="room"]'])
                capture_view(page, out_dir, "05b-decisions-room.png", overflow_checks, screenshots)
                click_if_present(page, ['#inspModeSwitch button[data-insp-mode="feed"]'])
                capture_view(page, out_dir, "05c-feed-inspector.png", overflow_checks, screenshots)
                click_if_present(page, ['#inspModeSwitch button[data-insp-mode="inspector"]'])

                # 6. Team (팀 / Devices Topology)
                click_if_present(page, ['.folder-tab[data-tab="devices"]', '[data-tab="devices"]'])
                capture_view(page, out_dir, "06-devices-topology.png", overflow_checks, screenshots)
            finally:
                context.close()
                browser.close()
    finally:
        _prune_chrome_code_sign_clones(pre_existing)

    overflow_failures = [c for c in overflow_checks if not c["ok"]]
    report = {
        "ok": len(page_errors) == 0 and len(nav_failures) == 0,
        "url": url,
        "out_dir": str(out_dir),
        "screenshots": screenshots,
        "overflow_checks": overflow_checks,
        "overflow_failures": overflow_failures,
        "nav_checks": nav_checks,
        "nav_failures": nav_failures,
        "console_errors": console_errors,
        "page_errors": page_errors,
    }
    print(json.dumps(report, indent=2, ensure_ascii=False))
    return 1 if (page_errors or nav_failures) else 0


def main() -> int:
    parser = argparse.ArgumentParser(description="Capture UI v4 screenshots and audit JS/overflow.")
    parser.add_argument("--url", default="http://127.0.0.1:8787/", help="teamd UI URL")
    parser.add_argument("--out-dir", default="/tmp/ui-v4-audit", help="Output directory for PNGs")
    args = parser.parse_args()
    return run_audit(args.url, Path(args.out_dir))


if __name__ == "__main__":
    sys.exit(main())
