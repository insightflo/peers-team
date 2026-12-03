#!/usr/bin/env python3
"""Playwright UI v4 visual & JS-error audit script for peers-team console.

Captures screenshots of every tab and key sub-view at 1440x900 using Google Chrome,
checks for horizontal page overflow and console/page errors, and prints a JSON
audit report to stdout.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path
from typing import Any

CHROME_EXECUTABLE = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"


def click_if_present(page: Any, selectors: list[str], wait_ms: int = 250) -> str | None:
    for sel in selectors:
        loc = page.locator(sel)
        if loc.count() > 0:
            loc.first.click()
            page.wait_for_timeout(wait_ms)
            return sel
    return None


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

            # 0. Portfolio
            click_if_present(page, ['.folder-tab[data-tab="portfolio"]', '[data-tab="portfolio"]'])
            capture_view(page, out_dir, "00-portfolio.png", overflow_checks, screenshots)

            # 1. WBS Gantt & Calendar
            click_if_present(page, ['.folder-tab[data-tab="wbs"]', '[data-tab="wbs"]'])
            click_if_present(page, ['button[data-wbsmode="gantt"]'])
            capture_view(page, out_dir, "01a-wbs-gantt.png", overflow_checks, screenshots)
            click_if_present(page, ['button[data-wbsmode="calendar"]'])
            capture_view(page, out_dir, "01b-calendar.png", overflow_checks, screenshots)

            # 2. Tasks Kanban & Swimlane/Matrix
            click_if_present(page, ['.folder-tab[data-tab="tasks"]', '[data-tab="tasks"]'])
            click_if_present(page, ['button[data-tmode="kanban"]'])
            capture_view(page, out_dir, "02a-kanban.png", overflow_checks, screenshots)
            click_if_present(page, ['button[data-tmode="matrix"]'])
            capture_view(page, out_dir, "02b-swimlane.png", overflow_checks, screenshots)

            # 3. Areas Graph & Baalda/Table access view
            click_if_present(page, ['.folder-tab[data-tab="areas"]', '[data-tab="areas"]'])
            click_if_present(page, ['button[data-amode="map"]'])
            capture_view(page, out_dir, "03a-areas-graph.png", overflow_checks, screenshots)
            click_if_present(
                page,
                [
                    'button:has-text("Baalda")',
                    'button:has-text("권한")',
                    'button[data-amode="table"]',
                ],
            )
            capture_view(page, out_dir, "03b-baalda-access.png", overflow_checks, screenshots)

            # 4. Inflight
            click_if_present(page, ['.folder-tab[data-tab="inflight"]', '[data-tab="inflight"]'])
            capture_view(page, out_dir, "04-inflight.png", overflow_checks, screenshots)

            # 5. Threads: Meeting/Feed channel, 4-lane Decision board, 2x2 Quadrant
            click_if_present(page, ['.folder-tab[data-tab="threads"]', '[data-tab="threads"]'])
            click_if_present(page, ['#inspModeSwitch button[data-insp-mode="feed"]'])
            capture_view(page, out_dir, "05a-meeting-channel.png", overflow_checks, screenshots)
            click_if_present(page, ['#inspModeSwitch button[data-insp-mode="inspector"]'])
            click_if_present(page, ['button[data-thmode="lanes"]'])
            capture_view(page, out_dir, "05b-decision-4lane.png", overflow_checks, screenshots)
            click_if_present(page, ['button[data-thmode="quadrant"]'])
            capture_view(page, out_dir, "05c-quadrant-2x2.png", overflow_checks, screenshots)

            # 6. Devices Topology
            click_if_present(page, ['.folder-tab[data-tab="devices"]', '[data-tab="devices"]'])
            capture_view(page, out_dir, "06-devices-topology.png", overflow_checks, screenshots)
        finally:
            context.close()
            browser.close()

    overflow_failures = [c for c in overflow_checks if not c["ok"]]
    report = {
        "ok": len(page_errors) == 0,
        "url": url,
        "out_dir": str(out_dir),
        "screenshots": screenshots,
        "overflow_checks": overflow_checks,
        "overflow_failures": overflow_failures,
        "console_errors": console_errors,
        "page_errors": page_errors,
    }
    print(json.dumps(report, indent=2, ensure_ascii=False))
    return 1 if page_errors else 0


def main() -> int:
    parser = argparse.ArgumentParser(description="Capture UI v4 screenshots and audit JS/overflow.")
    parser.add_argument("--url", default="http://127.0.0.1:8787/", help="teamd UI URL")
    parser.add_argument("--out-dir", default="/tmp/ui-v4-audit", help="Output directory for PNGs")
    args = parser.parse_args()
    return run_audit(args.url, Path(args.out_dir))


if __name__ == "__main__":
    sys.exit(main())
