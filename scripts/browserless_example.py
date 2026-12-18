"""Minimal Playwright workflow that runs on a Browserless managed browser.

Browserless serves remote Chromium at its Playwright WebSocket endpoint. The
Playwright calls stay the same as a local workflow; only the launch call changes
to connect() against the Browserless endpoint.

    .venv/Scripts/python.exe scripts/browserless_example.py

Reads BROWSERLESS_TOKEN from the environment (see .env.example and
docs/browserless.md).
"""

from __future__ import annotations

import os
import sys
from urllib.parse import quote

from playwright.sync_api import sync_playwright

# US West (SFO) region; the EU endpoint and regional patterns are listed at
# https://docs.browserless.io/baas/connection-url-patterns
BROWSERLESS_ENDPOINT = "wss://production-sfo.browserless.io/chromium/playwright"
TARGET_URL = "https://example.com/"


def browserless_url(token: str) -> str:
    """Browserless WebSocket URL with the token as the query parameter."""
    return f"{BROWSERLESS_ENDPOINT}?token={quote(token, safe='')}"


def get_page_title(token: str) -> str:
    with sync_playwright() as p:
        # Connect to the remote browser instead of launching a local one.
        browser = p.chromium.connect(browserless_url(token))
        try:
            context = browser.new_context()
            page = context.new_page()
            page.goto(TARGET_URL)
            return page.title()
        finally:
            browser.close()


def main() -> int:
    token = os.environ.get("BROWSERLESS_TOKEN", "").strip()
    if not token:
        print(
            "BROWSERLESS_TOKEN is not set. Set it in the environment "
            "(see .env.example and docs/browserless.md).",
            file=sys.stderr,
        )
        return 1
    try:
        title = get_page_title(token)
    except Exception as exc:
        # The Browserless URL carries the token; never echo it.
        message = str(exc).replace(quote(token, safe=""), "***").replace(token, "***")
        print(f"Browserless connection failed: {message}", file=sys.stderr)
        return 1
    print(f"The page's title is: {title}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
