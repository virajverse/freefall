# Freefall Native Windows UI (`freefall-ui`)

A native Rust desktop app for **Windows 10 & Windows 11** built with **Direct2D, DirectWrite, DWM, and Win32 Layered Windows** inside [`clients/windows`](../clients/windows). It shares the macOS safety, privacy, capture, memory, and voice settings where the operating systems allow them. Settings can download and install a Windows MSI after the signed release manifest, SHA-256, and Authenticode publisher verify. Release signing requires the configuration described in [Windows release signing](windows-release-signing.md); builds without a trusted update key use manual updates.

## Key Capabilities

- **System Tray & Floating Command Box (`360 px`):** Ask bar, microphone push-to-talk button, hotkey hints, Live mode toggle, `Dry-run | Background | Drive | Guide` mode switcher, Private single-app scope picker, Answer card (`Copy` / `Insert`), live action step stream, and `Recent` runs list.
- **Transparent Click-Through Companion Overlay:** Per-monitor layered overlay (`WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE`) excluded from screen capture via `SetWindowDisplayAffinity` unless explicitly shared. Renders the animated **Drop** buddy, smooth Bezier flight + trail, listening rings, confirmation countdown pills, speech bubbles, and on-screen guide annotations (`box`, `circle`, `ellipse`, `line`, `arrow`, `stroke`, `pen`, `marker`, `step`, `label`, `card`, `answer`).
- **Speech-to-Text (`STT`) & Neural Text-to-Speech (`TTS`):**
  - **STT Engines:** `groq:whisper-large-v3-turbo` (default), `groq:whisper-large-v3`, `openai:gpt-4o-mini-transcribe`, `whisper-local`, Parakeet, Canary, Whisper Small, Whisper Turbo (on-device ONNX), and zero-key `google-free` (`SpeechRecognition`). Pin Auto, English, Spanish, French, German, Portuguese, Arabic, Hindi, Chinese, Japanese, Korean, Russian, Italian, Dutch, Polish, Turkish, or Ukrainian.
  - **TTS Engines:** Free **Edge-TTS (`edge-tts`, 322+ voices)** via persistent local worker (sends reply text to Microsoft), optional local HTTP server (`local-server` at `http://127.0.0.1:5050`, which falls back to Edge TTS if unavailable), Windows installed/offline voices, and optional OpenAI Realtime cloud voices. OpenAI Cloud sends reply text to OpenAI; Windows Offline keeps speech on the PC.
- **Security & Privacy:** API keys are encrypted per-user with **Windows DPAPI** in `%APPDATA%\Freefall\keys.dpapi`. Screen capture waits for provider-specific disclosure, masks focused password fields, and fails closed when it cannot verify the mask. Drive mode requires interactive consent; pointer tolerance, emergency stop shortcut, action pacing, sign-in launch, and microphone selection are configurable.
- **Memory & Notes:** Recent user tasks and stated preferences stay under `%USERPROFILE%\.freefall`; the app sends only the bounded context through `memory.set` to the connected brain. App notes use the shared versioned format.
- **7-Tab Settings, 5-Step Onboarding, History & Export:** Configure models/keys/Base URLs, Privacy scope, Drawings & Buddy glide speed, Voice & Hotkeys (with 1-click Edge-TTS setup + live `▶ Test` preview), per-app Notes, 6-clock latency timelines (`see | send | think | act | app | check`), and transcript export.
- **Live Free Model Discovery & Single-Key Auto-STT:** Saving an API key in **Settings → Brain & Keys** automatically queries the live `/models` endpoint (`gemini`, `groq`, `openrouter`, `vercel`, `openai`, `anthropic`, `deepseek`, `ollama`, `lmstudio`, `openai-compatible`), opens the interactive **Model Dropdown** filtered to free / free-tier / local models by default with work-role badges (`Screen (Brain)`, `Voice (STT)`, `Live Voice`, `Text only`), includes a Gemini `2.5 Flash | 3.8 Flash | 4 Hydrogen` switcher, and automatically pairs `gemini` / `groq` / `openai` keys with matching STT (`Gemini Audio STT`, `Groq Whisper Turbo`, or `OpenAI Transcribe`).

## Build & Run

```powershell
git clone https://github.com/virajverse/freefall.git
cd freefall

# 1. Python brain + voice packages
python -m venv .venv
.\.venv\Scripts\pip install -e ".[dev,windows-voice]"

# 2. Build Release Windows Native UI
cd clients
$env:CARGO_TARGET_DIR = "C:\ft"
cargo build --release -p freefall-windows --bin freefall-ui --offline
```

Launch without any console window via [`clients/windows/packaging/freefall-ui.cmd`](../clients/windows/packaging/freefall-ui.cmd) or directly:

- `freefall-ui.exe` — Starts in the system tray and opens Onboarding / Command Box
- `freefall-ui.exe --settings` / `--settings-voice` / `--settings-keys` — Opens Settings directly to General, Voice & Shortcuts, or Brain & Keys
- `freefall-ui.exe --onboarding` — Opens the 5-step Setup Wizard
- `freefall-ui.exe --demo` — Opens the offline Buddy & Design Strip showcase
- `freefall-ui.exe --self-test` — Verifies Direct2D, theme tokens, draw geometry, buddy physics, DPAPI encryption, and shareable window enumeration

## Tests

```powershell
cd clients
$env:CARGO_TARGET_DIR = "C:\ft"
cargo test -p freefall-protocol -p freefall-client-core -p freefall-windows --offline
```

## Shortcuts

- `Ctrl+Shift+Space` — Toggle the floating Command Box
- `Ctrl+Space` — Push to talk / stop active recording
- `Esc` (once) — Clear screen drawings
- `Esc` (twice within 1 s) — Emergency stop (halts brain, stops spoken TTS, releases held inputs)
- **Updates:** The MSI-installed app can download and install a Windows MSI after the signed update manifest, SHA-256, and Authenticode publisher verify. Builds without a trusted update key direct users to Releases for manual updates.
