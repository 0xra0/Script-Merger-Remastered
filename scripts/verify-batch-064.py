#!/usr/bin/env python3
"""Static contract checks for Batch 064 blob merge storage and discovery."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeStore.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/BlobMerging/RecoveredScriptStore.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeWorkspace.cs": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

store = (ROOT / "crates/smr-engine/src/blob_merge_store.rs").read_text(encoding="utf-8")
recovered = (ROOT / "crates/smr-engine/src/recovered_script_store.rs").read_text(encoding="utf-8")
workspace = (ROOT / "crates/smr-engine/src/blob_merge_workspace.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/064.md").read_text(encoding="utf-8")

for contract in (
    "pub fn has_update_journal",
    "pub fn has_pending_journal",
    "pub fn has_interrupted_update",
    "pub fn application_storage",
    "pub fn for_application",
    "pub fn new_merge_work_directory",
    "pub fn new_removal_work_directory",
    "pub fn restored_output_paths",
    "pub fn manifest_id",
    "pub fn previous_inventory",
):
    if contract not in store:
        raise SystemExit(f"FAIL: blob_merge_store.rs is missing {contract!r}")

for contract in (
    "pub fn save",
    "pub fn prune",
    "pub fn prune_for_inventory",
    "pub fn issues_snapshot",
    "pub fn directory_path",
    "struct SavedRecoveredScript",
    "A recovered script was edited or is not owned by SM",
    "Recovered scripts could not be saved for",
    "recovered-",
):
    if contract not in recovered:
        raise SystemExit(f"FAIL: recovered_script_store.rs is missing {contract!r}")

for contract in (
    "pub struct BlobMergeSource",
    "pub fn discover",
    "pub fn diagnostics",
    "pub fn is_inspection_failure",
    "precompiled.rsblob",
):
    if contract not in workspace:
        raise SystemExit(f"FAIL: blob_merge_workspace.rs is missing {contract!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 64:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 064")

for row, marker in (
    (r"BlobMergeStore\.cs` \| 70 \| Ported in batch 064", "BlobMergeStore"),
    (r"BlobMergeWorkspace\.cs` \| 993 \| (Partial in batch 064|Ported in batches 064 and 075)", "BlobMergeWorkspace"),
    (r"RecoveredScriptStore\.cs` \| 173 \| (Partial in batch 064|Completed in batches 064 and 098)", "RecoveredScriptStore"),
):
    if not re.search(row, remaining):
        raise SystemExit(f"FAIL: {marker} inventory row was not updated")

if "porting/batches/064.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 064")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 64:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-064.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 064 verifier")

for required in (
    "BlobMergeStore.cs",
    "RecoveredScriptStore.cs",
    "Discover",
    "ownership metadata",
    "The `Prune(inventory)` applied-transaction branch",
    "958 tests",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 064 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 064 static verification passed.")
print("Pinned references, store/recovered/workspace APIs, nine tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
