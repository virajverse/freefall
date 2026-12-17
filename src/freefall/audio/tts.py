"""Freefall Neural Text-to-Speech backend (Viraj Edge-TTS + Viraj Server + Windows SAPI).

Zero API key required for Microsoft Edge Neural voices (`edge-tts`, 322+ voices
including English & Hindi/Hinglish), plus offline Windows SAPI fallback and
optional local Viraj Studio server (`http://127.0.0.1:5050`) support.
"""

from __future__ import annotations

import argparse
import asyncio
import json
import os
import re
import subprocess
import sys
import tempfile
import uuid
from pathlib import Path
from typing import Any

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
    """Normalize markdown/Unicode smart quotes into clean speakable text (ported from Viraj server.js)."""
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
    cmd = [sys.executable, "-m", "pip", "install", "--quiet", "edge-tts>=7.0.0", "SpeechRecognition>=3.10.0"]
    proc = subprocess.run(cmd, capture_output=True, text=True)
    if proc.returncode == 0:
        return True, "Installed edge-tts and SpeechRecognition in Brain venv."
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


def synthesize_viraj_server_mp3(text: str, voice: str, rate: str, pitch: str, server_url: str, out_path: Path) -> None:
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


def synthesize_sapi_wav(text: str, rate_pct: int, out_path: Path) -> None:
    """Offline Windows SAPI WAV synthesis using PowerShell System.Speech (0 external deps)."""
    if sys.platform != "win32":
        raise RuntimeError("Windows SAPI unavailable on non-Windows platform")
    clean = clean_text_for_speech(text)
    if not clean:
        raise ValueError("empty text")
    sapi_rate = max(-10, min(10, round(rate_pct / 10)))
    ps_script = (
        "Add-Type -AssemblyName System.Speech; "
        "$s = New-Object System.Speech.Synthesis.SpeechSynthesizer; "
        f"$s.Rate = {sapi_rate}; "
        f"$s.SetOutputToWaveFile('{str(out_path).replace(chr(39), chr(39)*2)}'); "
        f"$s.Speak('{clean.replace(chr(39), chr(39)*2)}'); "
        "$s.Dispose()"
    )
    flags = getattr(subprocess, "CREATE_NO_WINDOW", 0)
    proc = subprocess.run(
        ["powershell", "-NoProfile", "-WindowStyle", "Hidden", "-Command", ps_script],
        capture_output=True,
        text=True,
        creationflags=flags,
    )
    if proc.returncode != 0 or not out_path.is_file():
        raise RuntimeError(proc.stderr.strip() or "SAPI synthesis failed")


def _rate_to_pct(rate: str) -> int:
    m = re.match(r"^([+-]?\d+)%?$", (rate or "+0%").strip())
    return int(m.group(1)) if m else 0


async def synthesize_one(req: dict[str, Any]) -> dict[str, Any]:
    text = str(req.get("text") or "").strip()
    if not text:
        return {"id": req.get("id"), "ok": False, "error": "empty text"}

    engine = str(req.get("engine") or "edge").strip().lower()
    voice = str(req.get("voice") or DEFAULT_VOICE).strip()
    rate = str(req.get("rate") or "+0%").strip()
    pitch = str(req.get("pitch") or "+0Hz").strip()
    server_url = str(req.get("server_url") or DEFAULT_SERVER_URL).strip()
    out_dir = Path(tempfile.gettempdir()) / "freefall_tts"
    out_dir.mkdir(parents=True, exist_ok=True)
    stem = f"ff_{uuid.uuid4().hex[:10]}"

    try:
        if engine == "system":
            wav_path = out_dir / f"{stem}.wav"
            await asyncio.to_thread(synthesize_sapi_wav, text, _rate_to_pct(rate), wav_path)
            return {"id": req.get("id"), "ok": True, "path": str(wav_path), "engine": "system"}

        if engine == "viraj-server":
            mp3_path = out_dir / f"{stem}.mp3"
            try:
                await asyncio.to_thread(synthesize_viraj_server_mp3, text, voice, rate, pitch, server_url, mp3_path)
                return {"id": req.get("id"), "ok": True, "path": str(mp3_path), "engine": "viraj-server"}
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
    p = argparse.ArgumentParser(description="Freefall Viraj Edge-TTS worker and utilities")
    p.add_argument("--status", action="store_true")
    p.add_argument("--install", action="store_true")
    p.add_argument("--list-voices", action="store_true")
    p.add_argument("--worker", action="store_true")
    p.add_argument("--text", help="Speak text to temp audio file and print JSON result")
    p.add_argument("--voice", default=DEFAULT_VOICE)
    p.add_argument("--rate", default="+0%")
    p.add_argument("--pitch", default="+0Hz")
    p.add_argument("--engine", default="edge", choices=["edge", "viraj-server", "system"])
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
