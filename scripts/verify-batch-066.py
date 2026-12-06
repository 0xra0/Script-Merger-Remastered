#!/usr/bin/env python3
"""Static contract checks for Batch 066 transaction apply/restore."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCE = "src/WitcherScriptMerger.Engine/Merging/BlobMergeTransaction.cs"
manifest = (ROOT / "porting/csharp-reference.sha256").read_text(encoding="utf-8").splitlines()
expected = next((line.split()[0] for line in manifest if line.endswith("  " + REFERENCE)), None)
if expected is None:
    raise SystemExit(f"FAIL: C# reference is not pinned: {REFERENCE}")
actual = hashlib.sha256((ROOT / REFERENCE).read_bytes()).hexdigest()
if actual != expected:
    raise SystemExit(f"FAIL: pinned C# reference changed: {REFERENCE}")

transaction = (ROOT / "crates/smr-engine/src/blob_merge_transaction.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/066.md").read_text(encoding="utf-8")

for contract in (
    "pub type ReconcileInventory",
    "fn move_file_no_replace",
    "fn preserve_workspace",
    "fn current_hash",
    "pub fn apply",
    "fn apply_changes",
    "fn previous_settings_hash",
    "struct InventoryRestore",
    "fn restore_settings",
    "fn strip_settings_sections",
    "fn split_lines_with_endings",
    "fn restore_inventory",
    "fn prepare_inventory_restore",
    "fn write_inventory_restore",
    "pub fn recover_interrupted",
    "pub fn restore",
    "fn restore_state",
    "fn lookup_ignore_case",
    "fn mod_is_updated",
):
    if contract not in transaction:
        raise SystemExit(f"FAIL: blob_merge_transaction.rs is missing {contract!r}")

for message in (
    "Embedded recovery state must use the same merge inventory.",
    "Restore the existing managed merge before applying another.",
    "An interrupted merge needs recovery: ",
    "Missing merge manifest: ",
    "The candidate belongs to a different Mods folder.",
    "New source was installed; rescan before applying: ",
    "A disabled-source backup already exists: ",
    "Candidate output changed.",
    "An output mod folder already exists: ",
    "A merged output already exists; preserve or remove its existing merge first: ",
    "Shared output requires its normal merge inventory update.",
    "The merge inventory was not part of the reviewed inputs.",
    "The merge inventory changed; rebuild the candidate.",
    "Load order changed; rebuild the candidate.",
    "Compiled output requires the reviewed load-order update.",
    "Source changed during apply: ",
    "Candidate output changed during apply.",
    "Load order changed during apply.",
    "The merge inventory changed during apply.",
    "The merge source workspace already exists.",
    "The saved merge belongs to a different game Documents folder.",
    "Source backup changed; automatic restore is unsafe: ",
    "An adopted merge recovery copy is missing or changed.",
    "The normal merge inventory changed during rollback.",
    "The normal merge inventory changed during restore.",
    "Interrupted and active merges do not match.",
):
    if message not in transaction:
        raise SystemExit(f"FAIL: C# message {message!r} is missing")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 66:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 066")

row = r"BlobMergeTransaction\.cs` \| 880 \| Ported in batches 065–066"
if not re.search(row, remaining):
    raise SystemExit("FAIL: BlobMergeTransaction inventory row was not updated")

if "porting/batches/066.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 066")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 66:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-066.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 066 verifier")

for required in (
    "journal saved before any installed file changes",
    "reverse-order rollback",
    "MergeSourceLocations",
    "line-based logic mirroring",
    "Four transaction tests",
    "969 tests",
    "BlobMergeUpdate",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 066 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 066 static verification passed.")
print("Pinned reference, apply/restore/recovery API, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
