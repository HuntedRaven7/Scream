#!/usr/bin/env python3
"""Recompute SHA-256 and size for model catalog entries after a revision bump.

Used by CI (`catalog-rehash` workflow) when Renovate bumps a Hugging Face
revision; hosted Mend Renovate does not support postUpgradeTasks.
"""

import hashlib
import pathlib
import re
import sys
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parents[1]
CATALOG = ROOT / "models" / "catalog.toml"


def download_and_hash(url: str) -> tuple[str, int]:
    digest = hashlib.sha256()
    total = 0
    with urllib.request.urlopen(url, timeout=60) as response:
        while chunk := response.read(1024 * 1024):
            digest.update(chunk)
            total += len(chunk)
    return digest.hexdigest(), total


def main() -> int:
    target = sys.argv[1] if len(sys.argv) > 1 else None
    text = CATALOG.read_text()
    blocks = text.split("[[models]]")
    for i, block in enumerate(blocks[1:], 1):
        match = re.search(r'^id\s*=\s*"([^"]+)"', block, re.M)
        if not match or (target and match.group(1) != target):
            continue
        urls = re.findall(r'^url\s*=\s*"([^"]+)"', block, re.M)
        for url in urls:
            sha, size = download_and_hash(url)
            block = re.sub(r'^sha256\s*=\s*"[^"]+"', f'sha256 = "{sha}"', block, count=1, flags=re.M)
            block = re.sub(r'^size_bytes\s*=\s*\d+', f'size_bytes = {size}', block, count=1, flags=re.M)
        blocks[i] = block
    CATALOG.write_text("[[models]]".join(blocks))
    print(f"Updated hashes in {CATALOG.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
