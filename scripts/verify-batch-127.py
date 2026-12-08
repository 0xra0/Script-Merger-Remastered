#!/usr/bin/env python3
"""Static contract checks for Batch 127 (clippy-clean workspace)."""
from __future__ import annotations

import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
engine = ROOT / "crates/smr-engine/src"
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/127.md").read_text(encoding="utf-8")

builder = (engine / "blob_merge_builder.rs").read_text(encoding="utf-8")
if 'path.replace(\'/\', "/")' in builder:
    raise SystemExit("FAIL: the no-op separator replacement is back")
if "MAIN_SEPARATOR_STR" not in builder:
    raise SystemExit("FAIL: the builder does not normalize to the OS separator")

lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
for lint in ("clippy::too_many_arguments", "clippy::type_complexity", "clippy::result_large_err"):
    if lint not in lib:
        raise SystemExit(f"FAIL: the documented allow for {lint} is missing")
if "cfg_attr(test, allow(clippy::field_reassign_with_default))" not in lib:
    raise SystemExit("FAIL: the test-only fixture allowance is missing")

ui = (engine / "ui_text.rs").read_text(encoding="utf-8")
if "cfg_attr" in ui or "clippy::result_unit_err" not in ui:
    raise SystemExit("FAIL: dotnet_format lost its documented unit-error allowance")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 127:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 127")

if "porting/batches/127.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 127")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 127:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-127.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 127 verifier")

for required in ("286", "zero", "MAIN_SEPARATOR", "1225", "82 PASS"):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 127 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 127 static verification passed.")
print("Separator fix, documented allowances, docs and installer are present.")
