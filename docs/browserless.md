# Browserless managed browsers

`scripts/browserless_example.py` is a minimal Playwright (Python) workflow that
runs on a Browserless managed Chromium instead of a local browser. It connects
over Playwright's WebSocket protocol, opens `https://example.com/` and prints
the page title.

## Setup

1. Create a Browserless account and copy the API token from
   <https://browserless.io/account/>.
2. The optional extra `browserless` in `pyproject.toml` pins Playwright
   (`playwright==1.66.0`). Install it into `.venv` with your Python package
   manager, for example:

   ```powershell
   .\.venv\Scripts\python.exe python -m pip install -e ".[browserless]"
   ```

   No local browser binaries are needed: Playwright drives the remote browser.
3. Put the token in the `BROWSERLESS_TOKEN` environment variable. See
   `.env.example`. Keep the token out of tracked files.

   PowerShell:

   ```powershell
   $env:BROWSERLESS_TOKEN = "your-token"
   ```

   bash/zsh:

   ```bash
   export BROWSERLESS_TOKEN=your-token
   ```

## Run

```powershell
.\.venv\Scripts\python.exe scripts\browserless_example.py
```

Expected output:

```text
The page's title is: Example Domain
```

The script reads `BROWSERLESS_TOKEN` from the environment at run time. When it
is missing, the script exits with code 1 and a short message. Errors never echo
the token.

## Endpoint

The script uses the US West (SFO) Playwright endpoint
`wss://production-sfo.browserless.io/chromium/playwright?token=...`. Playwright's
native protocol needs the client version to match the Browserless server; the
project pins `playwright==1.66.0`. For the EU region, CDP (`connect_over_cdp`) or
other connection URL patterns, see
<https://docs.browserless.io/baas/connection-url-patterns>. To connect a
different Playwright workflow, replace its browser launch with
`chromium.connect(...)` against the Browserless URL.
