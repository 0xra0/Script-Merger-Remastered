#!/usr/bin/env python3
"""Static contract checks for Batch 075 workspace load pipeline."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeWorkspace.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeArtifacts.cs": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

workspace = (ROOT / "crates/smr-engine/src/blob_merge_workspace.rs").read_text(encoding="utf-8")
artifacts = (ROOT / "crates/smr-engine/src/blob_merge_artifacts.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/075.md").read_text(encoding="utf-8")

for contract in (
    "pub struct ModInputs",
    "pub enum RecoveredBlob",
    "pub struct RetainedAdoption",
    "pub fn load(",
    "pub fn hash_if_present(",
    "pub fn is_content_blob(",
    "fn record_previous_outputs(",
    "fn find_moved_sources(",
    "fn sources_after_previous_merge(",
    "fn selection_after_previous_merge(",
    "fn read_vanilla_sources(",
    "fn in_load_order(",
    "fn numbered_enums(",
    "fn read_blobs(",
    "fn read_loose_scripts(",
    "fn keep_what_parses(",
    "fn recover_blob(",
    "fn recover_selected_blobs(",
    "fn can_recover(",
    "fn add_module(",
    "fn add_recovered_files(",
    "fn snapshot_unparsed_scripts(",
    "fn add_original(",
    "fn read_retained_adoptions(",
    "fn recover_and_save(",
    "fn fingerprint_recovery_types(",
    "fn recover(",
    "pub fn recover_additional(",
    "pub fn recover_additional" if False else "pub fn recover_additional(",
    "An update was interrupted. Close The Witcher 3 and refresh to recover the merge.",
    "Some mod.io states or priorities are unavailable. Check the selected mod.io and Game Documents folders before merging.",
    "Vanilla script sources are required to recover and merge compiled edits.",
    "must contain one blob at content/precompiled.rsblob to be merged.",
    "Saved merge ownership changed or is missing.",
    "The selected source was not checked. Refresh conflicts before merging.",
    "Mod.io sources are read-only and cannot be merged.",
    "cannot be fully recovered:",
):
    if contract not in workspace:
        raise SystemExit(f"FAIL: blob_merge_workspace.rs is missing {contract!r}")

for contract in (
    "pub const MAXIMUM_BYTES",
    "pub const MAXIMUM_DISK_FILES",
    "pub const MAXIMUM_DISK_BYTES",
    "pub fn identity(",
    "pub fn get<",
    "pub fn clear_memory(",
    "pub fn hits(",
    "pub fn builds(",
    "pub fn record_build(",
):
    if contract not in artifacts:
        raise SystemExit(f"FAIL: blob_merge_artifacts.rs is missing {contract!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 75:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 075")

for row, marker in (
    (r"BlobMergeArtifacts\.cs` \| 242 \| (Ported in batch 075|Ported in batches 019 and 075)", "BlobMergeArtifacts"),
    (r"BlobMergeWorkspace\.cs` \| 993 \| Ported in batches 064 and 075", "BlobMergeWorkspace"),
):
    if not re.search(row, remaining):
        raise SystemExit(f"FAIL: {marker} inventory row was not updated")

if "porting/batches/075.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 075")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 75:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-075.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 075 verifier")

for required in (
    "KeepWhatParses",
    "parallel recovery",
    "Three load tests",
    "1007 tests",
    "memory tier",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 075 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 075 static verification passed.")
print("Pinned references, load pipeline and artifact cache APIs, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
