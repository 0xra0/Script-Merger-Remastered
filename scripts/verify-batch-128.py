#!/usr/bin/env python3
"""Static contract checks for Batch 128 (post-lint full sweep)."""
from __future__ import annotations

import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/128.md").read_text(encoding="utf-8")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 128:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 128")

if "porting/batches/128.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 128")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 128:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-128.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 128 verifier")

for required in ("84 PASS", "1524", "1225", "zero"):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 128 note is missing {required!r}")
if "normalized_value" not in batch.lower():
    raise SystemExit("FAIL: the note does not tie the sweep to the Batch 126/127 changes")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 128 static verification passed.")
print("The post-lint sweep result, docs and installer hook are present.")
