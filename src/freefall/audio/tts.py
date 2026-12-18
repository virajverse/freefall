"""Freefall Text-to-Speech backend (Edge-TTS, OpenAI Realtime, local server, SAPI).

Zero API key required for Microsoft Edge Neural voices (`edge-tts`, 322+ voices
including English & Hindi/Hinglish), plus offline Windows SAPI fallback and
optional local TTS HTTP server (`http://127.0.0.1:5050`) support.
"""

from __future__ import annotations

import argparse
import asyncio
import base64
import importlib
import json
import os
import re
import ssl
import subprocess
import sys
import tempfile
import uuid
import wave
from pathlib import Path
from typing import Any
from urllib.parse import urlencode

import certifi
from websockets.asyncio.client import connect

from ..config import ws_proxy

DEFAULT_VOICE = "en-US-ChristopherNeural"
DEFAULT_SERVER_URL = "http://127.0.0.1:5050"

# Curated preset neural voices surfaced directly in Settings > Voice & Shortcuts
CURATED_VOICES: list[tuple[str, str]] = [
    ("en-US-ChristopherNeural", "English (US) · Christopher (Male)"),
    ("en-US-AriaNeural", "English (US) · Aria (Female)"),
    ("en-IN-PrabhatNeural", "English (India) · Prabhat (Male)"),
    ("en-IN-NeerjaNeural", "English (India) · Neerja (Female)"),
    ("hi-IN-MadhurNeural", "Hindi / Hinglish · Madhur (Male)"),
    ("hi-IN-SwaraNeural", "Hindi / Hinglish · Swara (Female)"),
]


def clean_text_for_speech(text: str) -> str:
    """Normalize markdown/Unicode smart quotes into clean speakable text."""
    t = text or ""
    t = re.sub(r"```[\s\S]*?```", " code snippet ", t)
    t = re.sub(r"`([^`]+)`", r"\1", t)
    t = re.sub(r"\[([^\]]+)\]\([^)]+\)", r"\1", t)
    t = t.replace("\u2018", "'").replace("\u2019", "'")
    t = t.replace("\u201c", '"').replace("\u201d", '"')
    t = t.replace("\u2014", " - ").replace("\u2013", " - ").replace("\u2026", "...")
    t = re.sub(r"[*#_~>|]", " ", t)
    t = re.sub(r"[\r\n]+", " ", t)
    t = re.sub(r"[\ud800-\udfff]", "", t)
    t = re.sub(r"\s+", " ", t).strip()
    return t


def status_info() -> dict[str, Any]:
    has_edge = False
    has_sr = False
    try:
        import edge_tts  # noqa: F401
        has_edge = True
    except ImportError:
        pass
    try:
        import speech_recognition  # noqa: F401
        has_sr = True
    except ImportError:
        pass
    return {
        "edge_tts": has_edge,
        "speech_recognition": has_sr,
        "default_voice": DEFAULT_VOICE,
    }


def install_deps() -> tuple[bool, str]:
    status = status_info()
    if status["edge_tts"] and status["speech_recognition"]:
        return True, "Edge-TTS and Free Google STT are already installed."
    if sys.prefix == sys.base_prefix:
        return False, "The bundled/system Python is not modified at runtime. Reinstall Freefall to repair its bundled voice engines."

    project_root = Path(__file__).resolve().parents[3]
    if (project_root / "pyproject.toml").is_file():
        cwd = project_root
        cmd = [sys.executable, "-m", "pip", "install", "--quiet", "-e", ".[windows-voice]"]
    else:
        return False, "Run the setup-brain.ps1 from this portable release to repair its voice engines."
    proc = subprocess.run(cmd, capture_output=True, text=True, cwd=cwd)
    if proc.returncode == 0:
        importlib.invalidate_caches()
        status = status_info()
        if status["edge_tts"] and status["speech_recognition"]:
            return True, "Edge-TTS and Free Google STT are ready in the Brain venv."
        missing = []
        if not status["edge_tts"]:
            missing.append("Edge-TTS")
        if not status["speech_recognition"]:
            missing.append("Free Google STT")
        return False, "Package install returned success, but import verification failed for " + " and ".join(missing) + "."
    msg = (proc.stderr or proc.stdout or "pip install failed").strip()
    return False, msg[-300:]


async def list_edge_voices() -> list[dict[str, str]]:
    import edge_tts

    raw = await edge_tts.list_voices()
    out = []
    for v in raw:
        out.append(
            {
                "name": v.get("ShortName", ""),
                "locale": v.get("Locale", ""),
                "gender": v.get("Gender", ""),
                "label": v.get("FriendlyName", v.get("ShortName", "")),
            }
        )
    return out


async def synthesize_edge_mp3(text: str, voice: str, rate: str, pitch: str, out_path: Path) -> None:
    import edge_tts

    clean = clean_text_for_speech(text)
    if not clean:
        raise ValueError("empty text")
    v = re.sub(r"[^a-zA-Z0-9_-]", "", voice or DEFAULT_VOICE) or DEFAULT_VOICE
    r = rate or "+0%"
    p = pitch or "+0Hz"
    comm = edge_tts.Communicate(clean, v, rate=r, pitch=p)
    await comm.save(str(out_path))


def synthesize_local_server_mp3(text: str, voice: str, rate: str, pitch: str, server_url: str, out_path: Path) -> None:
    import httpx

    base = (server_url or DEFAULT_SERVER_URL).rstrip("/")
    clean = clean_text_for_speech(text)
    payload = {
        "text": clean,
        "voice": voice or DEFAULT_VOICE,
        "rate": rate or "+0%",
        "pitch": pitch or "+0Hz",
    }
    with httpx.Client(timeout=15.0) as client:
        resp = client.post(f"{base}/api/synthesize", json=payload)
        resp.raise_for_status()
        out_path.write_bytes(resp.content)


def synthesize_sapi_wav(text: str, rate_pct: int, out_path: Path, voice: str = "") -> None:
    """Offline Windows SAPI WAV synthesis using PowerShell System.Speech (0 external deps)."""
    if sys.platform != "win32":
        raise RuntimeError("Windows SAPI unavailable on non-Windows platform")
    system_root = os.environ.get("SystemRoot")
    if not system_root:
        raise RuntimeError("Windows system folder is unavailable.")
    powershell = Path(system_root) / "System32" / "WindowsPowerShell" / "v1.0" / "powershell.exe"
    if not powershell.is_file():
        raise RuntimeError("Windows PowerShell is unavailable for SAPI synthesis.")
    clean = clean_text_for_speech(text)
    if not clean:
        raise ValueError("empty text")
    sapi_rate = max(-10, min(10, round(rate_pct / 10)))
    selected = (voice or "").strip().replace("'", "''")
    select_voice = (
        f"$voice = $s.GetInstalledVoices() | Where-Object {{ $_.VoiceInfo.Name -eq '{selected}' }} | Select-Object -First 1; "
        "if ($null -eq $voice) { throw 'The selected Windows speech voice is not installed.' }; "
        f"$s.SelectVoice('{selected}'); "
        if selected
        else ""
    )
    ps_script = (
        "Add-Type -AssemblyName System.Speech; "
        "$s = New-Object System.Speech.Synthesis.SpeechSynthesizer; "
        + select_voice
        + f" $s.Rate = {sapi_rate}; "
        f"$s.SetOutputToWaveFile('{str(out_path).replace(chr(39), chr(39)*2)}'); "
        f"$s.Speak('{clean.replace(chr(39), chr(39)*2)}'); "
        "$s.Dispose()"
    )
    flags = getattr(subprocess, "CREATE_NO_WINDOW", 0)
    proc = subprocess.run(
        [str(powershell), "-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", "-"],
        input=ps_script,
        capture_output=True,
        text=True,
        creationflags=flags,
    )
    if proc.returncode != 0:
        raise RuntimeError(proc.stderr.strip() or "SAPI synthesis failed")
    try:
        with out_path.open("rb") as audio_file:
            header = audio_file.read(12)
            audio_file.seek(0, os.SEEK_END)
            size = audio_file.tell()
    except OSError:
        raise RuntimeError("SAPI did not create an audio file.") from None
    if size <= 44 or not header.startswith(b"RIFF") or header[8:12] != b"WAVE":
        raise RuntimeError("SAPI returned an invalid WAV file.")


def _rate_to_pct(rate: str) -> int:
    m = re.match(r"^([+-]?\d+)%?$", (rate or "+0%").strip())
    return int(m.group(1)) if m else 0


async def synthesize_openai_wav(text: str, voice: str, rate: str, api_key: str, out_path: Path) -> None:
    """Synthesize with the Realtime API and save verified 24 kHz mono PCM."""
    key = (api_key or "").strip()
    if not key:
        raise RuntimeError("OpenAI spoken replies need an OpenAI API key.")
    allowed = {"alloy", "ash", "ballad", "coral", "echo", "sage", "shimmer", "verse", "marin", "cedar"}
    selected_voice = voice if voice in allowed else "alloy"
    speed = min(1.5, max(0.25, 1.0 + _rate_to_pct(rate) / 100.0))
    clean = clean_text_for_speech(text)[:4000]
    if not clean:
        raise ValueError("empty text")
    url = "wss://api.openai.com/v1/realtime?" + urlencode({"model": "gpt-realtime-2.1-mini"})
    ssl_context = ssl.create_default_context(cafile=certifi.where())
    total_audio = 0
    transcript_parts: list[str] = []
    audio_started = False
    response_completed = False
    session_config = {
        "type": "session.update",
        "session": {
            "type": "realtime",
            "instructions": "Read the user's provided text verbatim. Do not add, omit, or change words.",
            "output_modalities": ["audio"],
            "audio": {
                "output": {
                    "format": {"type": "audio/pcm", "rate": 24000},
                    "voice": selected_voice,
                    "speed": speed,
                }
            },
        },
    }
    speech_item = {
        "type": "conversation.item.create",
        "item": {
            "type": "message",
            "role": "user",
            "content": [{"type": "input_text", "text": clean}],
        },
    }
    response_request = {"type": "response.create", "response": {"output_modalities": ["audio"]}}
    out_path.parent.mkdir(parents=True, exist_ok=True)
    try:
        async with connect(
            url,
            ssl=ssl_context,
            additional_headers={"Authorization": f"Bearer {key}"},
            max_size=2 << 20,
            open_timeout=20,
            close_timeout=5,
            proxy=ws_proxy(url),
        ) as ws:
            await ws.send(json.dumps(session_config, separators=(",", ":")))
            while True:
                try:
                    event = json.loads(await asyncio.wait_for(ws.recv(), timeout=30))
                except asyncio.TimeoutError as exc:
                    raise RuntimeError("OpenAI Realtime session setup timed out.") from exc
                if event.get("type") == "session.updated":
                    break
                if event.get("type") == "error":
                    code = (event.get("error") or {}).get("code") or "session_error"
                    raise RuntimeError(f"OpenAI Realtime rejected the voice session ({code}).")

            await ws.send(json.dumps(speech_item, separators=(",", ":")))
            await ws.send(json.dumps(response_request, separators=(",", ":")))
            with wave.open(str(out_path), "wb") as wav:
                wav.setnchannels(1)
                wav.setsampwidth(2)
                wav.setframerate(24000)
                while True:
                    try:
                        event = json.loads(await asyncio.wait_for(ws.recv(), timeout=60))
                    except asyncio.TimeoutError as exc:
                        raise RuntimeError("OpenAI Realtime voice response timed out.") from exc
                    kind = event.get("type")
                    if kind == "response.output_audio.delta":
                        chunk = base64.b64decode(event.get("delta") or "", validate=True)
                        if len(chunk) % 2:
                            raise RuntimeError("OpenAI Realtime returned invalid PCM audio.")
                        total_audio += len(chunk)
                        if total_audio > 64 * 1024 * 1024:
                            raise RuntimeError("OpenAI Realtime voice response exceeded the 64 MiB limit.")
                        if chunk:
                            wav.writeframesraw(chunk)
                            audio_started = True
                    elif kind == "response.output_audio_transcript.delta":
                        transcript_parts.append(str(event.get("delta") or ""))
                    elif kind == "response.output_audio_transcript.done":
                        transcript = str(event.get("transcript") or "")
                        if transcript:
                            transcript_parts = [transcript]
                    elif kind == "response.done":
                        response = event.get("response") or {}
                        if response.get("status") != "completed":
                            raise RuntimeError("OpenAI Realtime did not complete the voice response.")
                        response_completed = True
                        break
                    elif kind == "error":
                        code = (event.get("error") or {}).get("code") or "response_error"
                        raise RuntimeError(f"OpenAI Realtime voice response failed ({code}).")
        spoken = " ".join("".join(transcript_parts).split())
        expected_words = re.findall(r"\w+", clean.casefold(), flags=re.UNICODE)
        spoken_words = re.findall(r"\w+", spoken.casefold(), flags=re.UNICODE)
        if not response_completed or not audio_started:
            raise RuntimeError("OpenAI Realtime returned no completed speech audio.")
        if not spoken_words or spoken_words != expected_words:
            raise RuntimeError("OpenAI Realtime speech did not match the requested text; using offline voice.")
    except Exception:
        try:
            out_path.unlink(missing_ok=True)
        except OSError:
            pass
        raise


async def synthesize_one(req: dict[str, Any]) -> dict[str, Any]:
    text = str(req.get("text") or "").strip()
    if not text:
        return {"id": req.get("id"), "ok": False, "error": "empty text"}

    engine = str(req.get("engine") or "edge").strip().lower()
    voice = str(req.get("voice") or "").strip()
    if engine != "system" and not voice:
        voice = DEFAULT_VOICE
    rate = str(req.get("rate") or "+0%").strip()
    pitch = str(req.get("pitch") or "+0Hz").strip()
    server_url = str(req.get("server_url") or DEFAULT_SERVER_URL).strip()
    api_key = str(req.get("api_key") or "")
    out_dir = Path(tempfile.gettempdir()) / "freefall_tts"
    out_dir.mkdir(parents=True, exist_ok=True)
    stem = f"ff_{uuid.uuid4().hex[:10]}"

    try:
        if engine == "openai":
            wav_path = out_dir / f"{stem}.wav"
            await synthesize_openai_wav(text, voice, rate, api_key, wav_path)
            return {"id": req.get("id"), "ok": True, "path": str(wav_path), "engine": "openai"}

        if engine == "system":
            wav_path = out_dir / f"{stem}.wav"
            await asyncio.to_thread(synthesize_sapi_wav, text, _rate_to_pct(rate), wav_path, voice)
            return {"id": req.get("id"), "ok": True, "path": str(wav_path), "engine": "system"}

        if engine in {"local-server", "viraj-server"}:
            mp3_path = out_dir / f"{stem}.mp3"
            try:
                await asyncio.to_thread(synthesize_local_server_mp3, text, voice, rate, pitch, server_url, mp3_path)
                return {"id": req.get("id"), "ok": True, "path": str(mp3_path), "engine": engine}
            except Exception:
                pass  # Fall through cleanly to built-in Edge-TTS / SAPI

        mp3_path = out_dir / f"{stem}.mp3"
        try:
            await synthesize_edge_mp3(text, voice, rate, pitch, mp3_path)
            return {"id": req.get("id"), "ok": True, "path": str(mp3_path), "engine": "edge"}
        except Exception as edge_err:
            if sys.platform == "win32":
                wav_path = out_dir / f"{stem}.wav"
                try:
                    await asyncio.to_thread(synthesize_sapi_wav, text, _rate_to_pct(rate), wav_path)
                    return {
                        "id": req.get("id"),
                        "ok": True,
                        "path": str(wav_path),
                        "engine": "system-fallback",
                        "note": str(edge_err)[:160],
                    }
                except Exception as sapi_err:
                    return {"id": req.get("id"), "ok": False, "error": f"{edge_err}; fallback: {sapi_err}"}
            return {"id": req.get("id"), "ok": False, "error": str(edge_err)}
    except Exception as exc:
        return {"id": req.get("id"), "ok": False, "error": str(exc)}


async def worker_loop() -> None:
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8")
    loop = asyncio.get_running_loop()
    reader = asyncio.StreamReader()
    protocol = asyncio.StreamReaderProtocol(reader)
    await loop.connect_read_pipe(lambda: protocol, sys.stdin.buffer)
    while True:
        raw = await reader.readline()
        if not raw:
            break
        line = raw.decode("utf-8", errors="replace").strip()
        if not line:
            continue
        try:
            req = json.loads(line)
        except json.JSONDecodeError as exc:
            res = {"ok": False, "error": f"bad json: {exc}"}
        else:
            if req.get("cmd") == "quit":
                break
            if req.get("cmd") == "status":
                res = {"id": req.get("id"), "ok": True, **status_info()}
            else:
                res = await synthesize_one(req)
        print(json.dumps(res, ensure_ascii=True), flush=True)


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(description="Freefall Edge-TTS worker and utilities")
    p.add_argument("--status", action="store_true")
    p.add_argument("--install", action="store_true")
    p.add_argument("--list-voices", action="store_true")
    p.add_argument("--worker", action="store_true")
    p.add_argument("--text", help="Speak text to temp audio file and print JSON result")
    p.add_argument("--voice", default=DEFAULT_VOICE)
    p.add_argument("--rate", default="+0%")
    p.add_argument("--pitch", default="+0Hz")
    p.add_argument("--engine", default="edge", choices=["edge", "local-server", "viraj-server", "system", "openai"])
    p.add_argument("--server-url", default=DEFAULT_SERVER_URL)
    args = p.parse_args(argv)

    if args.status:
        print(json.dumps(status_info(), ensure_ascii=True), flush=True)
        return 0
    if args.install:
        ok, msg = install_deps()
        print(json.dumps({"ok": ok, "message": msg}, ensure_ascii=True), flush=True)
        return 0 if ok else 1
    if args.list_voices:
        voices = asyncio.run(list_edge_voices())
        print(json.dumps({"ok": True, "voices": voices}, ensure_ascii=True), flush=True)
        return 0
    if args.worker:
        if sys.platform == "win32":
            # ProactorEventLoop on Windows does not always support connect_read_pipe on stdin
            while True:
                line = sys.stdin.readline()
                if not line:
                    break
                line = line.strip()
                if not line:
                    continue
                try:
                    req = json.loads(line)
                except json.JSONDecodeError as exc:
                    res = {"ok": False, "error": f"bad json: {exc}"}
                else:
                    if req.get("cmd") == "quit":
                        break
                    if req.get("cmd") == "status":
                        res = {"id": req.get("id"), "ok": True, **status_info()}
                    else:
                        res = asyncio.run(synthesize_one(req))
                print(json.dumps(res, ensure_ascii=True), flush=True)
            return 0
        asyncio.run(worker_loop())
        return 0
    if args.text:
        res = asyncio.run(
            synthesize_one(
                {
                    "text": args.text,
                    "voice": args.voice,
                    "rate": args.rate,
                    "pitch": args.pitch,
                    "engine": args.engine,
                    "server_url": args.server_url,
                }
            )
        )
        print(json.dumps(res, ensure_ascii=True), flush=True)
        return 0 if res.get("ok") else 1
    p.print_help()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
