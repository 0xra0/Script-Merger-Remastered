#!/usr/bin/env python3
"""Static contract checks for Batch 071 inventory updates."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeInventory.cs": "porting/csharp-reference.sha256",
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

inventory = (ROOT / "crates/smr-engine/src/blob_merge_inventory.rs").read_text(encoding="utf-8")
workspace = (ROOT / "crates/smr-engine/src/blob_merge_workspace.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/071.md").read_text(encoding="utf-8")

for contract in (
    "pub fn deletion_paths(",
    "pub fn apply(",
    "pub fn reconcile(",
    "pub fn is_registered(",
    "pub fn restore(",
    "An existing merge already owns ",
    "The normal merge inventory is required.",
):
    if contract not in inventory:
        raise SystemExit(f"FAIL: blob_merge_inventory.rs is missing {contract!r}")

for contract in (
    "pub fn verify_snapshot(",
    "pub fn verify_source_set(",
    "pub fn tracked_source_paths<",
    "pub fn source_paths_for(",
    "pub fn is_inside(",
    "The installed script set changed. Refresh conflicts and try again.",
    "Script inputs were added or removed in ",
):
    if contract not in workspace:
        raise SystemExit(f"FAIL: blob_merge_workspace.rs is missing {contract!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 71:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 071")

for row, marker in (
    (r"BlobMergeInventory\.cs` \| 234 \| Ported in batch 071", "BlobMergeInventory"),
    (r"BlobMergeWorkspace\.cs` \| 993 \| (Partial in batch 064|Ported in batches 064 and 075)", "BlobMergeWorkspace"),
):
    if not re.search(row, remaining):
        raise SystemExit(f"FAIL: {marker} inventory row was not updated")

if "porting/batches/071.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 071")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 71:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-071.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 071 verifier")

for required in (
    "reconcile",
    "Three inventory tests",
    "993 tests",
    "VerifySourceSet",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 071 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 071 static verification passed.")
print("Pinned references, inventory and workspace-verification APIs, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
