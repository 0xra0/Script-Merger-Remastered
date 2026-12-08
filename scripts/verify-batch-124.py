#!/usr/bin/env python3
"""Static contract checks for Batch 124 full differential sweep."""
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
batch = (ROOT / "porting/batches/124.md").read_text(encoding="utf-8")

if "REDKIT_COMPILE_FULL_TREE" not in diff:
    raise SystemExit("FAIL: the opt-in full-tree case is missing")
if "redkit-full-vanilla-tree" not in diff:
    raise SystemExit("FAIL: the full-tree case label is missing")

if not re.search(r"84 checks|84 PASS", status + batch):
    raise SystemExit("FAIL: the 84-check sweep result is not recorded")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 124:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 124")

if "porting/batches/124.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 124")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 124:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-124.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 124 verifier")

for required in ("84 PASS", "1524", "1225"):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 124 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 124 static verification passed.")
print("The full-sweep result, docs and installer hook are present.")
