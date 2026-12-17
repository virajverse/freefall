"""Offline unit tests for live API-keyed model discovery and free/work tagging."""

from __future__ import annotations

import json

import httpx

from freefall.config import Config
from freefall.model_discovery import discover_models


def _mock(payload: dict, status: int = 200):
    seen = []

    def handler(request: httpx.Request) -> httpx.Response:
        seen.append(request)
        return httpx.Response(status, json=payload)

    return httpx.MockTransport(handler), seen


def test_openrouter_filters_free_and_tags_vision_vs_text():
    transport, _ = _mock(
        {
            "data": [
                {
                    "id": "openai/gpt-5",
                    "name": "GPT-5 Paid",
                    "architecture": {"input_modalities": ["text", "image"], "output_modalities": ["text"]},
                    "supported_parameters": ["tools"],
                    "pricing": {"prompt": "0.000005", "completion": "0.000015"},
                    "context_length": 128000,
                },
                {
                    "id": "google/gemini-2.5-flash-exp:free",
                    "name": "Gemini Free",
                    "architecture": {"input_modalities": ["text", "image"], "output_modalities": ["text"]},
                    "supported_parameters": ["tools"],
                    "pricing": {"prompt": "0", "completion": "0"},
                    "context_length": 1000000,
                },
                {
                    "id": "meta-llama/llama-3.3-70b:free",
                    "name": "Llama Free",
                    "architecture": {"input_modalities": ["text"], "output_modalities": ["text"]},
                    "supported_parameters": ["tools"],
                    "pricing": {"prompt": "0", "completion": "0"},
                    "context_length": 131072,
                },
            ]
        }
    )
    res = discover_models("openrouter", Config(), free_only=True, transport=transport)
    assert res["ok"] is True
    assert res["total_count"] == 3
    ids = [m["id"] for m in res["models"]]
    assert ids == ["google/gemini-2.5-flash-exp:free", "meta-llama/llama-3.3-70b:free"]
    assert res["models"][0]["role"] == "brain" and res["models"][0]["work"] == "Screen + Tools"
    assert res["models"][1]["role"] == "text" and res["models"][1]["work"] == "Text only"

    all_res = discover_models("openrouter", Config(), free_only=False, transport=transport)
    assert len(all_res["models"]) == 3


def test_gemini_classifies_brain_stt_and_live_and_skips_pro_when_free_only():
    transport, seen = _mock(
        {
            "models": [
                {
                    "name": "models/gemini-3.8-flash",
                    "displayName": "Gemini 3.8 Flash",
                    "supportedGenerationMethods": ["generateContent"],
                    "inputTokenLimit": 1048576,
                },
                {
                    "name": "models/gemini-4-hydrogen",
                    "displayName": "Gemini 4 Hydrogen",
                    "supportedGenerationMethods": ["generateContent"],
                    "inputTokenLimit": 1048576,
                },
                {
                    "name": "models/gemini-4-live",
                    "displayName": "Gemini 4 Live",
                    "supportedGenerationMethods": ["bidiGenerateContent"],
                    "inputTokenLimit": 131072,
                },
                {
                    "name": "models/gemini-2.5-pro",
                    "displayName": "Gemini 2.5 Pro",
                    "supportedGenerationMethods": ["generateContent"],
                    "inputTokenLimit": 1048576,
                },
                {
                    "name": "models/text-embedding-004",
                    "displayName": "Embedding",
                    "supportedGenerationMethods": ["embedContent"],
                    "inputTokenLimit": 2048,
                },
            ]
        }
    )
    res = discover_models("gemini", Config(), api_key="test-key", free_only=True, transport=transport)
    assert res["ok"] is True
    assert seen[0].headers.get("x-goog-api-key") == "test-key"
    specs = [m["spec"] for m in res["models"]]
    assert "gemini:gemini-4-hydrogen" in specs
    assert "gemini:gemini-3.8-flash" in specs
    assert "gemini-live:gemini-4-live" in specs
    assert "gemini:gemini-2.5-pro" not in specs
    assert "models/text-embedding-004" not in str(specs)

    live = next(m for m in res["models"] if m["role"] == "live")
    assert live["work"] == "Live Voice"
    flash = next(m for m in res["models"] if m["id"] == "gemini-3.8-flash")
    assert flash["work"] == "Screen + STT"


def test_groq_separates_vision_brain_whisper_stt_and_text_only():
    transport, _ = _mock(
        {
            "data": [
                {"id": "qwen/qwen3.8-27b", "input_modalities": ["text", "image"], "context_window": 131072},
                {"id": "whisper-large-v3-turbo", "context_window": 448},
                {"id": "openai/gpt-oss-120b", "input_modalities": ["text"], "context_window": 131072},
            ]
        }
    )
    res = discover_models("groq", Config(), api_key="gsk_test", free_only=True, transport=transport)
    assert res["ok"] is True
    roles = [(m["id"], m["role"], m["work"]) for m in res["models"]]
    assert roles == [
        ("qwen/qwen3.8-27b", "brain", "Screen (Brain)"),
        ("whisper-large-v3-turbo", "stt", "Voice (STT)"),
        ("openai/gpt-oss-120b", "text", "Text only"),
    ]


def test_openai_strictly_paid_falls_back_cleanly_even_with_free_only():
    transport, _ = _mock(
        {
            "data": [
                {"id": "gpt-5.4"},
                {"id": "gpt-4o-mini-transcribe"},
                {"id": "gpt-realtime"},
                {"id": "tts-1"},
            ]
        }
    )
    res = discover_models("openai", Config(), api_key="sk-test", free_only=True, transport=transport)
    assert res["ok"] is True
    assert res["has_free_filter"] is False
    ids = [m["id"] for m in res["models"]]
    assert ids == ["gpt-5.4", "gpt-4o-mini-transcribe", "gpt-realtime"]
