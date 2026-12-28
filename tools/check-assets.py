#!/usr/bin/env python3
"""Verify the asset inventory against the files in the checkout."""
import hashlib
import json
from pathlib import Path
import sys


def main():
    root = Path(__file__).resolve().parents[1]
    entries = json.loads((root / "ASSETS.json").read_text(encoding="utf-8"))
    if not entries:
        sys.exit("ASSETS.json is empty")

    failures = 0
    seen = set()
    for entry in entries:
        name = entry["path"]
        path = (root / name).resolve()
        if not path.is_relative_to(root) or not path.is_file() or path in seen:
            print(f"{name}: expected a distinct file inside the checkout", file=sys.stderr)
            failures += 1
            continue
        seen.add(path)
        with path.open("rb") as asset:
            digest = hashlib.file_digest(asset, "sha256").hexdigest()
        if digest != entry["sha256"]:
            print(f"{name}: SHA-256 mismatch (found {digest})", file=sys.stderr)
            failures += 1

    print(f"{len(entries) - failures} of {len(entries)} asset checksums match")
    return int(failures != 0)


if __name__ == "__main__":
    sys.exit(main())
