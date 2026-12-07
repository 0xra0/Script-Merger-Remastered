#!/usr/bin/env python3
"""Static contract checks for Batch 090 merge reconciler and unregistered-output removal."""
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

validation = (ROOT / "crates/smr-engine/src/merge_reconciler.rs").read_text(encoding="utf-8")
preflight = ""
scope = ""
artifacts = ""
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/090.md").read_text(encoding="utf-8")

for contract in (
    "pub struct ReconcileLoadOrder",
    "pub struct MergeReconciler",
    "pub fn new(",
    "pub fn run(",
    "fn prepare_inventory(",
    "fn check_merges(",
    "fn keep_blocked_bundle_removals(",
    "fn should_prune(",
    "fn is_output_missing(",
    "fn cannot_confirm_missing(",
    "fn hash_source(",
    "fn check_sources(",
    "fn source_problems(",
    "fn remove_outdated_blob_merge(",
    "fn remove_blob_merges(",
    "fn find_linked_outputs(",
    "fn recover_interrupted_update(",
    "fn refresh_managed_sources(",
    "fn find_blob_changes(",
    "fn first_source_change_readonly(",
    "fn mark_changed_merges(",
    "fn offer_removal(",
    "fn first_affected_blob_merge(",
    "fn mark_source_outdated(",
    "fn should_remove_changes(",
    "fn is_still_current(",
    "fn load_order_content(",
    "fn should_remove_change(",
    "pub fn check_unregistered_outputs(",
    "fn remove_confirmed_outputs(",
    "fn refuse_interrupted_update(",
    "fn managed_outputs(",
):
    if contract not in validation:
        raise SystemExit(f"FAIL: merge_reconciler.rs is missing {contract!r}")

for message in (
    "A merge was kept because {0} could not be read. {1}",
    "The Mods folder could not be found: {0}",
    "Outdated: a merged output is missing: {0}",
    "Merge recovery information is incomplete: {0}",
    "Close The Witcher 3 before restoring unclaimed disabled scripts.",
    "Unregistered merged files could not be removed. The app will stay open.\\n\\n{0}",
    "An interrupted merge must be recovered before unregistered merged files can be removed.",
):
    if message not in validation:
        raise SystemExit(f"FAIL: merge_reconciler.rs is missing the C# message {message!r}")

inventory_source = (ROOT / "crates/smr-engine/src/merge_inventory.rs").read_text(encoding="utf-8")
for contract in (
    "pub fn remove_unregistered_merge_outputs",
    "Merged output is outside its mod directory.",
    "An active script already exists. The unclaimed disabled copy was kept: {0}",
):
    if contract not in inventory_source:
        raise SystemExit(f"FAIL: merge_inventory.rs is missing {contract!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 88:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 090")

for row, marker in (
    (r"Workflows/MergeReconciler\\.cs` \\| 833 \\| Ported in batch 090", "MergeReconciler"),
    (r"Inventory/UnregisteredMergeOutputs\\.cs` \\| 197 \\| Ported in batches 027 and 090", "UnregisteredMergeOutputs"),
):
    if not re.search(row, remaining):
        raise SystemExit(f"FAIL: {marker} inventory row was not updated")

if "porting/batches/090.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 090")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 88:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-090.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 090 verifier")

for required in (
    "MergeReconciler",
    "ReconcileLoadOrder",
    "remove_unregistered_merge_outputs",
    "check_unregistered_outputs",
    "1082 tests",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 090 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 090 static verification passed.")
print("Pinned references, reconciler and unregistered-removal APIs, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
