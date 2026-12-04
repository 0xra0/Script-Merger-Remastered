#!/usr/bin/env python3
"""Verify that the retained C# reference tree still matches its pinned hashes."""
from __future__ import annotations

import hashlib
import sys
from pathlib import Path

root = Path(__file__).resolve().parents[1]
manifest = root / "porting" / "csharp-reference.sha256"
failures: list[str] = []

for line in manifest.read_text(encoding="utf-8").splitlines():
    if not line.strip():
        continue
    expected, relative = line.split("  ", 1)
    path = root / relative
    if not path.is_file():
        failures.append(f"MISSING {relative}")
        continue
    actual = hashlib.sha256(path.read_bytes()).hexdigest()
    if actual != expected:
        failures.append(f"CHANGED {relative}: expected {expected}, got {actual}")

if failures:
    print("C# reference integrity check failed:", file=sys.stderr)
    print("\n".join(failures), file=sys.stderr)
    raise SystemExit(1)

print("C# reference integrity check passed.")
