#!/usr/bin/env python3
"""Static contract checks for Batch 108 vanilla-baseline compaction."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/Merging/BlobMergeInventoryState.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/Inventory/MergeInventoryStore.cs": "porting/csharp-reference.sha256",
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
store = (ROOT / "crates/smr-engine/src/merge_inventory_store.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/108.md").read_text(encoding="utf-8")

for contract in (
    "pub fn compact_vanilla_baseline(",
    "pub fn read_inventory_state(",
    "fn rebind_inventory(",
    "pub fn validate(",
    "describe_vanilla_baseline(",
    "pub fn save_with_vanilla(",
    "blob_merge_state_present",
):
    if contract not in transaction and contract not in store:
        raise SystemExit(f"FAIL: the compaction APIs are missing {contract!r}")

if "pub fn compact_vanilla_baseline(" not in transaction:
    raise SystemExit("FAIL: blob_merge_transaction.rs is missing compact_vanilla_baseline")
if "pub fn save_with_vanilla(" not in store:
    raise SystemExit("FAIL: merge_inventory_store.rs is missing save_with_vanilla")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 108:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 108")

if not re.search(
    r"Inventory/MergeInventoryStore\\.cs` \\| 142 \\| Partial in batch 027.028",
    remaining,
) and not re.search(
    r"Inventory/MergeInventoryStore\\.cs` \\| 142 \\| .*108",
    remaining,
):
    raise SystemExit("FAIL: MergeInventoryStore inventory row was not updated")

if "porting/batches/108.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 108")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 108:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-108.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 108 verifier")

for required in (
    "CompactVanillaBaseline",
    "save_with_vanilla",
    "rebind_inventory",
    "describe_vanilla_baseline",
    "1219",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 108 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 108 static verification passed.")
print("Pinned references, compaction APIs, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
