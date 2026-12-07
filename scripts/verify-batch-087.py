#!/usr/bin/env python3
"""Static contract checks for Batch 087 inventory merge outputs and conflict resolution."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/Workflows/MergeDeletionService.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/Inventory/MergeInventory.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/Inventory/FileMerger.cs": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

validation = (ROOT / "crates/smr-engine/src/merge_deletion_service.rs").read_text(encoding="utf-8")
preflight = ""
scope = ""
artifacts = ""
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/087.md").read_text(encoding="utf-8")

for contract in (
    "pub struct MergeDeletionError",
    "pub struct MergeDeletionService",
    "pub fn new(",
    "pub fn delete(",
    "pub fn prepare_blob_removal",
    "pub fn delete_merges(",
    "fn is_last_merge_using_bundle(",
    "fn delete_bundle(",
    "pub fn delete_empty_directories",
    "struct SettingsSnapshot",
    "fn approve_edited_outputs_host(",
):
    if contract not in validation:
        raise SystemExit(f"FAIL: merge_deletion_service.rs is missing {contract!r}")

for message in (
    "The compiled merge recovery information is missing from MergeInventory.xml. Restore the complete inventory before removing this merge.",
):
    if message not in validation:
        raise SystemExit(f"FAIL: merge_deletion_service.rs is missing the C# message {message!r}")

output_folder = (ROOT / "crates/smr-engine/src/merge_output_folder.rs").read_text(encoding="utf-8")
for contract in (
    "pub fn find_unstaged_merges",
    "pub struct BlockedBundleRemovals",
    "pub fn find_blocked_bundle_removals",
    "pub fn describe_lost_merges",
    "pub fn merged_bundle_content_root",
):
    if contract not in output_folder:
        raise SystemExit(f"FAIL: merge_output_folder.rs is missing {contract!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 76:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 087")

for row, marker in (
    (r"Workflows/MergeDeletionService\\.cs` \\| 257 \\| Ported in batch 087", "MergeDeletionService"),
):
    if not re.search(row, remaining):
        raise SystemExit(f"FAIL: {marker} inventory row was not updated")

if "porting/batches/087.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 087")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 76:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-087.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 087 verifier")

for required in (
    "delete_merges",
    "prepare_blob_removal",
    "find_blocked_bundle_removals",
    "Four tests",
    "1058 tests",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 087 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 087 static verification passed.")
print("Pinned references, deletion-service APIs, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
