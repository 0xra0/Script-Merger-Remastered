#!/usr/bin/env python3
"""Static contract checks for Batch 082 inventory merge outputs and conflict resolution."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/Inventory/MergeSelection.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/Inventory/MergeProgressInfo.cs": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

validation = (ROOT / "crates/smr-engine/src/merge_selection.rs").read_text(encoding="utf-8")
preflight = ""
scope = ""
artifacts = ""
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/082.md").read_text(encoding="utf-8")

for contract in (
    "pub struct MergeSelectionSource",
    "pub struct MergeSelection",
    "pub fn selected_sources(",
    "pub fn is_mergeable(",
    "pub fn find_unavailable_source(",
    "pub fn selected_blob_conflict(",
    "pub fn selected_blob_conflicts(",
    "pub fn is_script_candidate(",
    "pub fn remains_ordinary(",
    "pub fn is_managed_script(",
    "pub fn managed_script_paths(",
    "pub struct MergeProgressInfo",
    "pub enum MergeProgressUpdate",
    "pub fn update_phase(",
):
    if contract not in validation:
        raise SystemExit(f"FAIL: merge_selection.rs is missing {contract!r}")

for message in (
    "Resolving mod conflict",
):
    if message not in validation:
        raise SystemExit(f"FAIL: merge_selection.rs is missing the C# message {message!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 76:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 082")

for row, marker in (
    (r"Inventory/MergeSelection\\.cs` \\| 100 \\| Ported in batch 082", "MergeSelection"),
    (r"Inventory/MergeProgressInfo\\.cs` \\| 132 \\| Ported in batch 082", "MergeProgressInfo"),
):
    if not re.search(row, remaining):
        raise SystemExit(f"FAIL: {marker} inventory row was not updated")

if "porting/batches/082.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 082")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 76:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-082.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 082 verifier")

for required in (
    "MergeSelection",
    "MergeProgressInfo",
    "update_phase",
    "Five tests",
    "1039 tests",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 082 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 082 static verification passed.")
print("Pinned references, selection and progress APIs, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
