#!/usr/bin/env python3
"""Static contract checks for Batch 079 inventory merge outputs and conflict resolution."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/Inventory/Merge.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/Inventory/MergeOutputFolder.cs": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

validation = (ROOT / "crates/smr-engine/src/merge_output_folder.rs").read_text(encoding="utf-8")
preflight = ""
scope = ""
artifacts = ""
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/079.md").read_text(encoding="utf-8")

for contract in (
    "pub fn effective_category(",
    "pub fn get_merged_file(",
    "pub fn get_merged_bundle(",
    "pub fn get_output_file(",
    "pub fn has_staged_text(",
    "pub fn merge_get_mod_file(",
    "pub fn output_resolves(",
    "pub fn resolve_output(",
    "pub fn is_renamed_merge(",
    "pub fn is_renamed_output(",
    "pub fn is_disabled(",
    "pub fn find_disabled_target(",
    "pub fn find_renamed(",
    "pub fn has_resolved_conflict(",
):
    if contract not in validation:
        raise SystemExit(f"FAIL: merge_output_folder.rs is missing {contract!r}")

for message in (
    "Can't get bundle for file of category",
    "No bundle was recorded for mod",
):
    if message not in validation:
        raise SystemExit(f"FAIL: merge_output_folder.rs is missing the C# message {message!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 76:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 079")

for row, marker in (
    (r"Inventory/Merge\\.cs` \\| 100 \\| Ported in batch 079", "Merge"),
    (r"Inventory/MergeOutputFolder\\.cs` \\| 112 \\| Ported in batch 079", "MergeOutputFolder"),
):
    if not re.search(row, remaining):
        raise SystemExit(f"FAIL: {marker} inventory row was not updated")

if "porting/batches/079.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 079")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 76:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-079.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 079 verifier")

for required in (
    "output_resolves",
    "find_renamed",
    "has_resolved_conflict",
    "Four tests",
    "1027 tests",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 079 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 079 static verification passed.")
print("Pinned references, output-resolution APIs, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
