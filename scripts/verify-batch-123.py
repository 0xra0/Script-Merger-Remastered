#!/usr/bin/env python3
"""Static contract checks for Batch 123 diagnostic ordering."""
from __future__ import annotations

import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
compiler = (ROOT / "crates/wscompiler-core/src/compiler.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/123.md").read_text(encoding="utf-8")

start = compiler.find("Err(AssemblyFailure { problems, warnings }) => {")
if start < 0:
    raise SystemExit("FAIL: the assembly-failure branch is missing")
branch = compiler[start : start + 700]
warn_at = branch.find("warning_diagnostics(&warnings)")
problem_at = branch.find('problem_diagnostic("error", "C005", problem)')
if warn_at < 0 or problem_at < 0:
    raise SystemExit("FAIL: the branch no longer emits warnings and C005 errors")
if warn_at > problem_at:
    raise SystemExit("FAIL: the C005 errors are emitted before the deferred W001 warnings")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 123:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 123")

if "porting/batches/123.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 123")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 123:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-123.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 123 verifier")

for required in ("C005", "W001", "finally", "1225"):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 123 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 123 static verification passed.")
print("The warning-before-C005 ordering, docs and installer hook are present.")
print("This does not replace cargo test or the differential suite.")
