"""Live API-keyed model discovery with per-model role ("work") and free/paid tagging.

Fetches the active vendor's `/models` endpoint using the key supplied via env var
(never written to disk or CLI args), classifies each model by what work it can
perform in Freefall (`brain` = screen+tools, `stt` = voice-to-text, `live` =
realtime audio+video, `text` = text-only), tags free / free-tier / local models,
and optionally filters to free models only.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import sys
from dataclasses import asdict, dataclass
from pathlib import Path
from typing import Any

import httpx

from .config import Config
from .providers._http import _default_ssl_verify

TIMEOUT = httpx.Timeout(connect=6.0, read=12.0, write=6.0, pool=6.0)
MAX_BYTES = 16 * 1024 * 1024

ROLE_ORDER = {"brain": 0, "stt": 1, "live": 2, "text": 3}

_LOCAL_VISION_RE = re.compile(
    r"(?:vl\b|-vl|vision|llava|minicpm-v|pixtral|molmo|internvl|qwen[23](?:\.\d+)?vl|"
    r"gemma-?3|llama-?4|gpt-4o|gpt-5|gpt-6|claude|gemini)",
    re.IGNORECASE,
)


@dataclass
class DiscoveredModel:
    spec: str
    id: str
    label: str
    role: str  # brain | stt | live | text
    work: str  # e.g. "Screen + STT", "Screen (Brain)", "Voice (STT)", "Live Voice", "Text only"
    free: bool
    price_tag: str
    context: int = 0


def _is_zero_price(val: Any) -> bool:
    if val is None or val == "":
        return False
    try:
        return float(val) == 0.0
    except (TypeError, ValueError):
        return False


def _short_label(mid: str, display: str | None = None) -> str:
    raw = (display or "").strip()
    if raw and len(raw) <= 44:
        return raw
    tail = mid.split("/")[-1]
    return tail[:44]


def _parse_gemini(body: Any) -> list[DiscoveredModel]:
    items = body.get("models") if isinstance(body, dict) else None
    if not isinstance(items, list):
        raise ValueError("Gemini /models returned unexpected JSON")
    out: list[DiscoveredModel] = []
    skip_tokens = ("embedding", "aqa", "imagen", "veo", "bisociative", "attributor", "bison", "gecko", "-tts")
    for entry in items:
        if not isinstance(entry, dict):
            continue
        raw_name = str(entry.get("name") or "")
        mid = raw_name.removeprefix("models/").strip()
        if not mid:
            continue
        low = mid.lower()
        if any(tok in low for tok in skip_tokens) or low.startswith("gemini-1.0"):
            continue
        methods = entry.get("supportedGenerationMethods") or []
        if not isinstance(methods, list):
            methods = []
        ctx = int(entry.get("inputTokenLimit") or 0)
        label = _short_label(mid, entry.get("displayName"))

        if "bidiGenerateContent" in methods:
            out.append(
                DiscoveredModel(
                    spec=f"gemini-live:{mid}",
                    id=mid,
                    label=label,
                    role="live",
                    work="Live Voice",
                    free=True,
                    price_tag="Free tier",
                    context=ctx,
                )
            )
            continue

        if "generateContent" not in methods:
            continue

        if "computer-use" in low:
            out.append(
                DiscoveredModel(
                    spec=f"gemini-computer-use:{mid}",
                    id=mid,
                    label=label,
                    role="brain",
                    work="Computer Use",
                    free=False,
                    price_tag="Tier 1 / Paid",
                    context=ctx,
                )
            )
            continue

        is_pro_like = ("pro" in low or "ultra" in low or "deep-research" in low) and "flash" not in low
        is_free_tier = not is_pro_like
        is_gemma_text_only = low.startswith("gemma-") and "gemma-3" not in low and "gemma-4" not in low
        if is_gemma_text_only:
            role, work = "text", "Text only"
        else:
            role, work = "brain", "Screen + STT"

        out.append(
            DiscoveredModel(
                spec=f"gemini:{mid}",
                id=mid,
                label=label,
                role=role,
                work=work,
                free=is_free_tier,
                price_tag="Free tier" if is_free_tier else "Paid / Limited",
                context=ctx,
            )
        )
    return out


def _parse_groq(body: Any) -> list[DiscoveredModel]:
    items = body.get("data") if isinstance(body, dict) else None
    if not isinstance(items, list):
        raise ValueError("Groq /models returned unexpected JSON")
    out: list[DiscoveredModel] = []
    for entry in items:
        if not isinstance(entry, dict):
            continue
        if entry.get("active") is False:
            continue
        mid = str(entry.get("id") or "").strip()
        if not mid or mid.startswith("~") or "lyria-" in mid.lower():
            continue
        low = mid.lower()
        if any(tok in low for tok in ("guard", "orpheus", "playai", "tts")):
            continue
        ctx = int(entry.get("context_window") or 0)
        inputs = entry.get("input_modalities") or []
        label = _short_label(mid)

        if "whisper" in low:
            out.append(
                DiscoveredModel(
                    spec=f"groq:{mid}",
                    id=mid,
                    label=label,
                    role="stt",
                    work="Voice (STT)",
                    free=True,
                    price_tag="Free tier",
                    context=ctx,
                )
            )
            continue

        has_vision = ("image" in inputs) or bool(_LOCAL_VISION_RE.search(low))
        role = "brain" if has_vision else "text"
        work = "Screen (Brain)" if has_vision else "Text only"
        out.append(
            DiscoveredModel(
                spec=f"groq:{mid}",
                id=mid,
                label=label,
                role=role,
                work=work,
                free=True,
                price_tag="Free tier",
                context=ctx,
            )
        )
    return out


def _parse_openrouter(body: Any) -> list[DiscoveredModel]:
    items = body.get("data") if isinstance(body, dict) else None
    if not isinstance(items, list):
        raise ValueError("OpenRouter /models returned unexpected JSON")
    out: list[DiscoveredModel] = []
    for entry in items:
        if not isinstance(entry, dict):
            continue
        mid = str(entry.get("id") or "").strip()
        if not mid or mid.startswith("~") or "lyria-" in mid.lower():
            continue
        arch = entry.get("architecture") or {}
        inputs = arch.get("input_modalities") or []
        outputs = arch.get("output_modalities") or ["text"]
        if "text" not in outputs:
            continue
        params = entry.get("supported_parameters") or []
        pricing = entry.get("pricing") or {}
        is_free = mid.endswith(":free") or (_is_zero_price(pricing.get("prompt")) and _is_zero_price(pricing.get("completion")))
        has_img = "image" in inputs
        has_tools = "tools" in params
        if has_img:
            role = "brain"
            work = "Screen + Tools" if has_tools else "Screen (Vision)"
        else:
            role = "text"
            work = "Text only"
        out.append(
            DiscoveredModel(
                spec=f"openrouter:{mid}",
                id=mid,
                label=_short_label(mid, entry.get("name")),
                role=role,
                work=work,
                free=is_free,
                price_tag="Free" if is_free else "Paid",
                context=int(entry.get("context_length") or 0),
            )
        )
    return out


def _parse_vercel(body: Any) -> list[DiscoveredModel]:
    items = body.get("data") if isinstance(body, dict) else None
    if not isinstance(items, list):
        raise ValueError("Vercel /models returned unexpected JSON")
    out: list[DiscoveredModel] = []
    for entry in items:
        if not isinstance(entry, dict):
            continue
        if entry.get("type", "language") != "language":
            continue
        mid = str(entry.get("id") or "").strip()
        if not mid or mid.startswith("~") or "lyria-" in mid.lower():
            continue
        tags = entry.get("tags") or []
        mods = entry.get("modalities") or {}
        if "text" not in (mods.get("output") or ["text"]):
            continue
        pricing = entry.get("pricing") or {}
        is_free = _is_zero_price(pricing.get("input")) and _is_zero_price(pricing.get("output"))
        has_img = "vision" in tags or "image" in (mods.get("input") or [])
        has_tools = "tool-use" in tags or "tools" in (entry.get("supported_parameters") or [])
        role = "brain" if has_img else "text"
        work = ("Screen + Tools" if has_tools else "Screen (Vision)") if has_img else "Text only"
        out.append(
            DiscoveredModel(
                spec=f"vercel:{mid}",
                id=mid,
                label=_short_label(mid, entry.get("name")),
                role=role,
                work=work,
                free=is_free,
                price_tag="Free" if is_free else "Gateway credits",
                context=int(entry.get("context_window") or 0),
            )
        )
    return out


def _parse_openai(body: Any) -> list[DiscoveredModel]:
    items = body.get("data") if isinstance(body, dict) else None
    if not isinstance(items, list):
        raise ValueError("OpenAI /models returned unexpected JSON")
    out: list[DiscoveredModel] = []
    skip_tokens = ("dall-e", "tts-", "embedding", "moderation", "babbage", "davinci", "sora", "omni-moderation")
    for entry in items:
        if not isinstance(entry, dict):
            continue
        mid = str(entry.get("id") or "").strip()
        if not mid or mid.startswith("~") or "lyria-" in mid.lower():
            continue
        low = mid.lower()
        if any(tok in low for tok in skip_tokens):
            continue
        if "transcribe" in low or "whisper" in low:
            out.append(
                DiscoveredModel(
                    spec=f"openai:{mid}",
                    id=mid,
                    label=_short_label(mid),
                    role="stt",
                    work="Voice (STT)",
                    free=False,
                    price_tag="Key credits",
                )
            )
            continue
        if "realtime" in low:
            out.append(
                DiscoveredModel(
                    spec=f"openai-realtime:{mid}",
                    id=mid,
                    label=_short_label(mid),
                    role="live",
                    work="Live Voice",
                    free=False,
                    price_tag="Key credits",
                )
            )
            continue
        if not (low.startswith(("gpt-", "o1", "o3", "o4", "chatgpt-"))):
            continue
        has_img = low.startswith(("gpt-4o", "gpt-4.1", "gpt-4.5", "gpt-5", "gpt-6", "o3", "o4", "chatgpt-4o"))
        out.append(
            DiscoveredModel(
                spec=f"openai:{mid}",
                id=mid,
                label=_short_label(mid),
                role="brain" if has_img else "text",
                work="Screen (Brain)" if has_img else "Text only",
                free=False,
                price_tag="Key credits",
            )
        )
    return out


def _parse_anthropic(body: Any) -> list[DiscoveredModel]:
    items = body.get("data") if isinstance(body, dict) else None
    if not isinstance(items, list):
        raise ValueError("Anthropic /models returned unexpected JSON")
    out: list[DiscoveredModel] = []
    for entry in items:
        if not isinstance(entry, dict):
            continue
        mid = str(entry.get("id") or "").strip()
        if not mid or mid.startswith("~") or "lyria-" in mid.lower():
            continue
        out.append(
            DiscoveredModel(
                spec=f"anthropic:{mid}",
                id=mid,
                label=_short_label(mid, entry.get("display_name")),
                role="brain",
                work="Screen (Brain)",
                free=False,
                price_tag="Key credits",
            )
        )
    return out


def _parse_openai_compatible(vendor: str, body: Any, is_local_url: bool) -> list[DiscoveredModel]:
    items = body.get("data") if isinstance(body, dict) else None
    if not isinstance(items, list):
        raise ValueError(f"{vendor} /models returned unexpected JSON")
    out: list[DiscoveredModel] = []
    price_tag = "Local Free" if is_local_url else "Endpoint"
    for entry in items:
        if not isinstance(entry, dict):
            continue
        mid = str(entry.get("id") or "").strip()
        if not mid or mid.startswith("~") or "lyria-" in mid.lower():
            continue
        low = mid.lower()
        if "embedding" in low or "embed" in low:
            continue
        if "whisper" in low:
            out.append(
                DiscoveredModel(
                    spec=f"{vendor}:{mid}",
                    id=mid,
                    label=_short_label(mid),
                    role="stt",
                    work="Voice (STT)",
                    free=is_local_url,
                    price_tag=price_tag,
                )
            )
            continue
        inputs = entry.get("input_modalities") or []
        has_img = ("image" in inputs) or bool(_LOCAL_VISION_RE.search(low))
        role = "brain" if has_img else "text"
        work = "Screen (Vision)" if has_img else ("Local Chat" if is_local_url else "Text / Chat")
        out.append(
            DiscoveredModel(
                spec=f"{vendor}:{mid}",
                id=mid,
                label=_short_label(mid, entry.get("name")),
                role=role,
                work=work,
                free=is_local_url or mid.endswith(":free"),
                price_tag=price_tag,
                context=int(entry.get("context_length") or entry.get("context_window") or 0),
            )
        )
    if vendor == "deepseek" and not any(m.role == "stt" for m in out):
        out.append(
            DiscoveredModel(
                spec="deepseek:asr",
                id="asr",
                label="DeepSeek ASR",
                role="stt",
                work="Voice (STT)",
                free=False,
                price_tag="Key credits",
            )
        )
    return out


def _sort_models(models: list[DiscoveredModel], vendor: str) -> list[DiscoveredModel]:
    def key_fn(m: DiscoveredModel) -> tuple[int, int, str]:
        role_rank = ROLE_ORDER.get(m.role, 9)
        free_rank = 0 if m.free else 1
        # Highlight modern Gemini versions near top cleanly
        id_rank = m.id
        if vendor == "gemini":
            if m.id == "gemini-4-hydrogen":
                id_rank = "000"
            elif m.id == "gemini-3.8-flash":
                id_rank = "001"
            elif m.id == "gemini-2.5-flash":
                id_rank = "002"
            elif "4-" in m.id:
                id_rank = "010_" + m.id
            elif "3." in m.id:
                id_rank = "020_" + m.id
            elif "2.5" in m.id:
                id_rank = "030_" + m.id
        return (role_rank, free_rank, id_rank)

    return sorted(models, key=key_fn)


def discover_models(
    vendor: str,
    cfg: Config | None = None,
    *,
    base_url: str | None = None,
    api_key: str | None = None,
    free_only: bool = True,
    transport: httpx.BaseTransport | None = None,
) -> dict[str, Any]:
    """Query `vendor`'s live `/models` endpoint, classify roles/free status, and return structured dict."""
    v = vendor.strip().lower()
    if v in {"fake", "chatgpt", "codex"}:
        return {
            "ok": True,
            "vendor": v,
            "error": "",
            "note": "Built-in fixed mode (no remote model list)",
            "has_free_filter": False,
            "total_count": 0,
            "models": [],
        }

    cfg = cfg or Config()
    resolved_base = (base_url or cfg.base_url_unchecked(v) or "").rstrip("/")
    if not resolved_base:
        return {
            "ok": False,
            "vendor": v,
            "error": f"No base URL configured for {v}",
            "note": f"Enter a Base URL for {v} first.",
            "has_free_filter": False,
            "total_count": 0,
            "models": [],
        }

    key = api_key if api_key is not None else cfg.api_key(v)
    if v == "lmstudio" and not resolved_base.endswith("/v1"):
        resolved_base = f"{resolved_base}/v1"

    url = f"{resolved_base}/models"
    if v == "gemini":
        url = f"{resolved_base}/models?pageSize=200"

    headers: dict[str, str] = {"accept": "application/json", "user-agent": "freefall-discovery/1"}
    if key:
        if v == "gemini":
            headers["x-goog-api-key"] = key
        elif v == "anthropic":
            headers["x-api-key"] = key
            headers["anthropic-version"] = "2023-06-01"
        else:
            headers["authorization"] = f"Bearer {key}"

    is_local_url = resolved_base.startswith(("http://localhost", "http://127.0.0.1", "http://[::1]"))
    verify = _default_ssl_verify()
    try:
        with httpx.Client(timeout=TIMEOUT, transport=transport, follow_redirects=False, verify=verify) as client:
            resp = client.get(url, headers=headers)
            if resp.status_code >= 400:
                detail = resp.text[:160].strip()
                raise ValueError(f"HTTP {resp.status_code}" + (f": {detail}" if detail else ""))
            if len(resp.content) > MAX_BYTES:
                raise ValueError("Model catalog exceeded 16 MB limit")
            body = resp.json()
    except Exception as exc:
        msg = str(exc)
        if not key and v in {"gemini", "groq", "openai", "anthropic", "deepseek"}:
            msg = f"Save {v.upper()} API key first to fetch live models ({msg})"
        return {
            "ok": False,
            "vendor": v,
            "error": msg,
            "note": msg,
            "has_free_filter": False,
            "total_count": 0,
            "models": [],
        }

    try:
        if v == "gemini":
            parsed = _parse_gemini(body)
        elif v == "groq":
            parsed = _parse_groq(body)
        elif v == "openrouter":
            parsed = _parse_openrouter(body)
        elif v == "vercel":
            parsed = _parse_vercel(body)
        elif v == "openai":
            parsed = _parse_openai(body)
        elif v == "anthropic":
            parsed = _parse_anthropic(body)
        else:
            parsed = _parse_openai_compatible(v, body, is_local_url)
    except Exception as exc:
        return {
            "ok": False,
            "vendor": v,
            "error": str(exc),
            "note": str(exc),
            "has_free_filter": False,
            "total_count": 0,
            "models": [],
        }

    sorted_all = _sort_models(parsed, v)
    total_count = len(sorted_all)
    free_models = [m for m in sorted_all if m.free]
    has_free_filter = bool(free_models)

    if free_only and free_models:
        visible = free_models
        note = f"Showing {len(visible)} free / free-tier models (of {total_count})"
    elif free_only and total_count > 0:
        visible = sorted_all
        note = f"No $0 free tier on {v} — showing all {len(visible)} usable models on your key"
    else:
        visible = sorted_all
        note = f"Showing all {len(visible)} models"

    return {
        "ok": True,
        "vendor": v,
        "error": "",
        "note": note,
        "has_free_filter": has_free_filter,
        "total_count": total_count,
        "models": [asdict(m) for m in visible],
    }


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(description="Discover live models and roles for a provider")
    p.add_argument("--vendor", required=True)
    p.add_argument("--base-url", default="")
    p.add_argument("--all", action="store_true", help="Include paid models in addition to free ones")
    p.add_argument("--json", action="store_true")
    args = p.parse_args(argv)

    cfg = Config()
    res = discover_models(
        args.vendor,
        cfg,
        base_url=args.base_url.strip() or None,
        free_only=not args.all,
    )
    if args.json or True:
        print(json.dumps(res, ensure_ascii=True), flush=True)
    return 0 if res.get("ok") else 1


if __name__ == "__main__":
    raise SystemExit(main())
