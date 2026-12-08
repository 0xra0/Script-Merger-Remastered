#!/usr/bin/env python3
"""Static contract checks for Batch 129 (Rust-only repository)."""
from __future__ import annotations

import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/129.md").read_text(encoding="utf-8")
gitignore = (ROOT / ".gitignore").read_text(encoding="utf-8")

for rule in ("/src/", "*.zip", "*.patch", "*.sln", "*.cs", "*.csproj"):
    if rule not in gitignore:
        raise SystemExit(f"FAIL: .gitignore is missing {rule}")

tracked = subprocess.run(
    ["git", "ls-files"], cwd=ROOT, capture_output=True, text=True, check=True
).stdout.splitlines()
bad = [p for p in tracked if re.search(r"\.zip$|\.patch$|^src/|\.cs$|\.csproj$|\.sln$", p)]
if bad:
    raise SystemExit(f"FAIL: {len(bad)} C#/archive files are still tracked, e.g. {bad[0]}")

if not (ROOT / "src/WSCompiler.Core/Compilation.cs").exists():
    raise SystemExit("FAIL: the on-disk C# reference was deleted; differential validation needs it")
if not (ROOT / "porting/csharp-reference.sha256").exists():
    raise SystemExit("FAIL: the reference hash pin is missing")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 129:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 129")
if "porting/batches/129.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 129")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 129:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-129.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 129 verifier")

for required in ("filter-repo", "git rm --cached", "129"):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 129 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 129 static verification passed.")
print("Index is Rust-only, the on-disk reference is intact, docs and installer are wired.")
