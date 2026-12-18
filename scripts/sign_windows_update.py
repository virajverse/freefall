"""Sign a Windows release manifest with the key trusted by the bundled brain.

The raw Ed25519 private seed is supplied as base64 in
FREEFALL_UPDATE_ED25519_PRIVATE_KEY. It is never written to disk.
"""

from __future__ import annotations

import argparse
import base64
import binascii
import hashlib
import hmac
import json
import os
import re
from datetime import datetime, timezone
from pathlib import Path

from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

from freefall.update import FEED_REPO, MAX_ASSET_BYTES, load_keys, parse_manifest, verify_signature


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--msi", type=Path, required=True)
    parser.add_argument("--tag", required=True)
    parser.add_argument("--repo", required=True)
    parser.add_argument("--publisher", required=True, help="Authenticode certificate thumbprint")
    args = parser.parse_args()

    if not re.fullmatch(r"v(0|[1-9]\d{0,5})\.(0|[1-9]\d{0,5})\.(0|[1-9]\d{0,5})", args.tag):
        parser.error("tag must be vX.Y.Z")
    if not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", args.repo):
        parser.error("repo must be owner/name")
    if args.repo != FEED_REPO:
        parser.error("release repository does not match the bundled updater's feed")
    if not re.fullmatch(r"[0-9A-Fa-f]{40}", args.publisher):
        parser.error("publisher must be an Authenticode certificate thumbprint")
    version = args.tag[1:]
    msi = args.msi.resolve(strict=True)
    if not msi.is_file() or msi.name != f"Freefall-{version}-x64.msi":
        parser.error("MSI name must match the release tag")
    size = msi.stat().st_size
    if not 0 < size <= MAX_ASSET_BYTES:
        parser.error("MSI size is outside the updater's supported range")

    try:
        seed = base64.b64decode(os.environ.get("FREEFALL_UPDATE_ED25519_PRIVATE_KEY", ""), validate=True)
        private_key = Ed25519PrivateKey.from_private_bytes(seed)
    except (ValueError, binascii.Error):
        parser.error("FREEFALL_UPDATE_ED25519_PRIVATE_KEY must be a base64 encoded 32-byte seed")
    public = private_key.public_key().public_bytes(serialization.Encoding.Raw, serialization.PublicFormat.Raw)
    keys = load_keys()
    if not any(hmac.compare_digest(public, key) for key in keys):
        parser.error("the signing key is not trusted by the bundled brain's update_keys.json")

    digest = hashlib.sha256()
    with msi.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    manifest = {
        "schema": 1,
        "version": version,
        "tag": args.tag,
        "published": datetime.now(timezone.utc).isoformat(timespec="seconds").replace("+00:00", "Z"),
        "notes_url": f"https://github.com/{args.repo}/releases/tag/{args.tag}",
        "assets": {
            "windows-x64": {
                "name": msi.name,
                "sha256": digest.hexdigest(),
                "size": size,
                "publisher": args.publisher.upper(),
            }
        },
    }
    raw = (json.dumps(manifest, indent=2, ensure_ascii=True) + "\n").encode("utf-8")
    parse_manifest(raw)
    signature = base64.b64encode(private_key.sign(raw)) + b"\n"
    verify_signature(raw, signature, keys)
    (msi.parent / "freefall-update.json").write_bytes(raw)
    (msi.parent / "freefall-update.json.sig").write_bytes(signature)
    print("Signed Windows update manifest and verified it against the bundled public keys.")


if __name__ == "__main__":
    main()
