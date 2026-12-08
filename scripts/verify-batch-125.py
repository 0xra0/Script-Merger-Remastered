#!/usr/bin/env python3
"""Static contract checks for Batch 125 status UI refresh."""
from __future__ import annotations

import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
main = (ROOT / "crates/smr-app/src/main.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/125.md").read_text(encoding="utf-8")

start = lib.index("pub const PORTING_PROGRESS")
block = lib[start:]
for stale in ("NotStarted", "PortedNeedsDifferentialTests"):
    if stale in block:
        raise SystemExit(f"FAIL: PORTING_PROGRESS still contains {stale}")
if block.count("PortingState::PortedWithUnitTests") < 15:
    raise SystemExit("FAIL: not every porting area is marked validated")

if "PORT IN PROGRESS" in main:
    raise SystemExit("FAIL: the header still announces a port in progress")
if "RUST PORT · VALIDATED" not in main:
    raise SystemExit("FAIL: the validated banner is missing")
if "subsystems validated" not in main:
    raise SystemExit("FAIL: the sidebar status line is missing")
if "fn show_not_yet_ported" in main:
    raise SystemExit("FAIL: the not-yet-ported placeholder is still present")
if "app.shortcuts.reload(" not in main:
    raise SystemExit("FAIL: the shortcut editor does not load stored bindings")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 125:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 125")

if "porting/batches/125.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 125")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 125:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-125.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 125 verifier")

for required in ("RUST PORT", "VALIDATED", "1225"):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 125 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 125 static verification passed.")
print("The validated status UI, refreshed progress data, docs and installer are present.")
