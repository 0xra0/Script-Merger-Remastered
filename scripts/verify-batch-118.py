#!/usr/bin/env python3
"""Static contract checks for Batch 118 REDkit differential corpus."""
from __future__ import annotations

import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
diff = (ROOT / "scripts/verify-diff-csharp.sh").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/118.md").read_text(encoding="utf-8")

for contract in (
    "REDKIT_SCRIPTS",
    "REMASTERED_MODS",
    "REDKIT_COMPILE_FULL_TREE",
    "r4data/scripts",
    "modzzz_sharedutils",
    "modMCME_Remastered",
    "modbrothersinarms",
):
    if contract not in diff:
        raise SystemExit(f"FAIL: verify-diff-csharp.sh is missing {contract!r}")

if "redkit-full-vanilla-tree" not in diff:
    raise SystemExit("FAIL: the opt-in full-tree case is missing")

if not re.search(r"(61|82|84) checks", status):
    raise SystemExit("FAIL: PORT_STATUS does not record the 61-check differential suite")

if "porting/batches/118.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 118")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 118:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-118.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 118 verifier")

for required in (
    "1524",
    "6360176",
    "63,794",
    "61",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 118 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 118 static verification passed.")
print("Corpus wiring, measured results, docs and installer hook are present.")
print("This does not replace running scripts/verify-diff-csharp.sh with dotnet and cargo.")
