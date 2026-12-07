#!/usr/bin/env python3
"""Static contract checks for Batch 091 ordinary text-file merge and bundle repacking."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/Workflows/ScriptMergeService.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/Workflows/ModFolderRenameService.cs": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

validation = (ROOT / "crates/smr-engine/src/file_merger.rs").read_text(encoding="utf-8")
preflight = ""
scope = ""
artifacts = ""
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/091.md").read_text(encoding="utf-8")

for contract in (
    "pub struct MergeSourceInfo",
    "pub fn from_flat_file(",
    "pub fn from_bundle(",
    "pub struct FileMergeSelection",
    "pub struct FileMerger",
    "pub fn new(",
    "pub fn merge(",
    "fn merge_selections(",
    "fn refuse_incomplete_bundle_selections(",
    "fn refuse_incomplete_bundle(",
    "fn pack_bundle(",
    "fn merge_one_selection(",
    "fn pack_bundle_merges(",
    "fn merge_flat_selection(",
    "fn merge_bundle_selection(",
    "fn merge_text(",
    "fn confirm_output_overwrite(",
    "fn continue_after_canceled_merge(",
    "fn get_unpacked_files(",
    "fn unpack_file(",
    "pub fn repack_bundle(",
    "fn pack_new_bundle(",
    "fn clean_up_temp_files(",
    "fn clean_up_empty_directories(",
    "pub fn delete_directory(",
    "pub fn delete_empty_directories(",
    "fn record_merge_source(",
    "pub fn describe_lost_merges_text(",
):
    if contract not in validation:
        raise SystemExit(f"FAIL: file_merger.rs is missing {contract!r}")

for message in (
    "A merged bundle was left as it is, because packing it again would lose these merges, which have no staged text:",
    "This script belongs to a compiled merge. Refresh conflicts and use Create Selected Merges to update it.",
    "Merge {0} of {1} was canceled.",
    "Error unpacking Remastered bundle content.",
    "Non-critical error: Failed to delete temporary unpacked bundle content.",
    "Non-critical error: Failed to delete empty Merged Bundle Content directories.",
):
    if message not in validation:
        raise SystemExit(f"FAIL: file_merger.rs is missing the C# message {message!r}")

selection_source = (ROOT / "crates/smr-engine/src/merge_selection.rs").read_text(encoding="utf-8")
if "pub hash: Option<crate::merge_inventory::InventoryFileHash>" not in selection_source:
    raise SystemExit("FAIL: MergeSelectionSource is missing the C# FileHash record")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 88:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 091")

for row, marker in (
    (r"Inventory/FileMerger\\.cs` \\| 643 \\| Ported in batch 091", "FileMerger"),
):
    if not re.search(row, remaining):
        raise SystemExit(f"FAIL: {marker} inventory row was not updated")

if "porting/batches/091.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 091")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 88:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-091.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 091 verifier")

for required in (
    "FileMerger",
    "MergeSourceInfo",
    "delete_empty_directories",
    "1087 tests",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 091 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 091 static verification passed.")
print("Pinned references, file-merger APIs, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
