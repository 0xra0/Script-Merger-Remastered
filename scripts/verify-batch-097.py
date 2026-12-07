#!/usr/bin/env python3
"""Static contract checks for Batch 097 CSV merge inputs."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/Tools/CsvMergeInputs.cs": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

inputs = (ROOT / "crates/smr-engine/src/csv_merge_inputs.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/097.md").read_text(encoding="utf-8")

for contract in (
    "pub struct CsvMergePlan",
    "pub struct CsvMergeInputs",
    "pub fn prepare(",
    "fn stage(",
    "pub fn dispose(",
    "pub fn restore_output_padding(",
    "pub fn first_path(",
    "pub fn second_path(",
    "pub fn vanilla_path(",
    "pub fn has_conflicts(",
    "pub fn analyze(",
    "fn padding_length(",
    "fn decode(",
    "fn encode(",
    "fn quote(",
    "fn find_effect_groups(",
    "fn prepare_moved_effects(",
    "fn find_moves(",
    "fn same_group(",
    "struct Table",
    "fn parse_record(",
    "fn join<",
    "const MAXIMUM_INPUT_BYTES: usize = 16 * 1024 * 1024",
    "impl Drop for CsvMergeInputs",
):
    if contract not in inputs:
        raise SystemExit(f"FAIL: csv_merge_inputs.rs is missing {contract!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 97:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 097")

if not re.search(r"Tools/CsvMergeInputs\\.cs` \\| 461 \\| (Not ported|Ported in batch 097)", remaining):
    raise SystemExit("FAIL: CsvMergeInputs inventory row was not updated")

if "porting/batches/097.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 097")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 97:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-097.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 097 verifier")

for required in (
    "CsvMergePlan",
    "CsvMergeInputs",
    "restore_output_padding",
    "find_effect_groups",
    "parse_record",
    "16 MiB",
    "1140",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 097 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 097 static verification passed.")
print("Pinned references, CSV merge APIs, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
