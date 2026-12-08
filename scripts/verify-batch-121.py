#!/usr/bin/env python3
"""Static contract checks for Batch 121 live end-to-end validation."""
from __future__ import annotations

import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
index = (ROOT / "crates/smr-engine/src/mod_file_index.rs").read_text(encoding="utf-8")
settings = (ROOT / "crates/smr-engine/src/mod_file_index.rs").read_text(encoding="utf-8")
example = (ROOT / "crates/smr-engine/examples/end_to_end_real.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/121.md").read_text(encoding="utf-8")

# The SourceDirectory rule must match the C#: only Mod.io origins carry it.
if index.count(".origin\n") < 5:
    raise SystemExit("FAIL: the SourceDirectory fix sites are missing")
if re.search(r"\.origin\s*\n\s*\.is_none\(\)\s*\n\s*\.then\(\|\| source\.source_directory", index):
    raise SystemExit("FAIL: an inverted SourceDirectory site remains")

for contract in (
    "pub settings_path: Option<String>,",
    "current_settings_path: Option<String>,",
    "self.current_settings_path.as_deref().unwrap_or_default()",
    "pub fn set_load_order_snapshot(",
):
    if contract not in settings:
        raise SystemExit(f"FAIL: mod_file_index.rs is missing {contract!r}")

for contract in (
    "end_to_end_real",
    "prepare_execution",
    "blob_merge_workflow::run",
    "set_load_order_snapshot",
    "custom_load_order::save(",
    "copy_dir(",
):
    if contract not in example:
        raise SystemExit(f"FAIL: the e2e example is missing {contract!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 121:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 121")

if "porting/batches/121.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 121")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 121:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-121.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 121 verifier")

for required in (
    "SourceDirectory",
    "settings_path",
    "C005",
    "1225",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 121 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 121 static verification passed.")
print("The SourceDirectory fix, settings-path wiring, e2e example, docs and installer are present.")
print("This does not replace cargo fmt/check/test or running the e2e example against a real install.")
