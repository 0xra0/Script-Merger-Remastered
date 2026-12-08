#!/usr/bin/env python3
"""Static contract checks for Batch 065 transaction state plumbing."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/Merging/BlobMergeTransaction.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/Merging/BlobMergeStorage.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/Merging/BlobMergeInventoryState.cs": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

transaction = (ROOT / "crates/smr-engine/src/blob_merge_transaction.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/065.md").read_text(encoding="utf-8")

transaction = (ROOT / "crates/smr-engine/src/blob_merge_transaction.rs").read_text(encoding="utf-8")
if "fn compact_applied" not in transaction and "pub fn compact_vanilla_baseline" not in transaction:
    raise SystemExit("FAIL: blob_merge_transaction.rs has no baseline compaction entry point")

for contract in (
    "pub struct AppliedBlobMerge",
    "pub struct MergeRestoredOutput",
    "pub struct MergeInventoryChange",
    "pub struct MergeSidecarState",
    "EditedOutputs(BTreeMap<String, String>)",
    "pub fn uses_inventory",
    "pub fn storage_directory",
    "pub fn has_state",
    "pub fn set_inventory_state",
    "pub fn inventory_digest",
    "fn read_inventory_state",
    "fn rebind_inventory",
    "fn read(",
    "pub fn read_applied",
    "fn validate_applied",
    "fn check_inventory",
    "fn check_root",
    "fn matches(",
    "fn owned_settings",
    "fn suppressed(",
    "fn is_script",
    "fn script_inputs",
    "fn files_without_links",
    "pub fn write_atomic",
    "fn missing_output_directories",
    "pub fn remove_empty_outputs",
    "pub fn validate(",
    "pub fn find_edited_outputs",
    "pub fn inspect",
    "pub fn cleanup_workspace",
    "pub fn cleanup_adopted_outputs",
    "pub fn cleanup_recorded",
):
    if contract not in transaction:
        raise SystemExit(f"FAIL: blob_merge_transaction.rs is missing {contract!r}")

for message in (
    "The managed merge state is too large.",
    "Invalid managed mod identity.",
    "Invalid vanilla baseline identity.",
    "Invalid managed file identity.",
    "Duplicate managed file identity.",
    "A managed source is outside the participating script folders.",
    "Invalid managed source read path.",
    "An adjacent loose copy must be suppressed or overridden by a merged file.",
    "Unknown output mod folder or file type.",
    "Compiled and loose merged scripts must use separate mod folders.",
    "A managed output path is not canonical.",
    "Managed paths cannot traverse links:",
    "Vanilla scripts changed or are missing; rescan before rebuilding the merge.",
    "Updated source is active: ",
    "Managed source backup changed or is missing: ",
    "New source needs remerging: ",
    "Merged output changed or is missing: ",
    "Reference input changed or is missing: ",
    "Load order changed; review the managed merge.",
):
    if message not in transaction:
        raise SystemExit(f"FAIL: C# message {message!r} is missing")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 65:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 065")

for row, marker in (
    (r"BlobMergeInventoryState\.cs` \| 151 \| Ported in batch 065", "BlobMergeInventoryState"),
    (r"BlobMergeStorage\.cs` \| 90 \| Ported in batch 065", "BlobMergeStorage"),
    (r"BlobMergeTransaction\.cs` \| 880 \| (Partial in batches 065|Ported in batches 065–066)", "BlobMergeTransaction"),
):
    if not re.search(row, remaining):
        raise SystemExit(f"FAIL: {marker} inventory row was not updated")

if "porting/batches/065.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 065")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 65:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-065.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 065 verifier")

for required in (
    "BlobMergeStorage.cs",
    "BlobMergeInventoryState.cs",
    "documented platform difference",
    "Seven tests",
    "965 tests",
    "Apply",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 065 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 065 static verification passed.")
print("Pinned references, transaction state API, C# messages, seven tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
