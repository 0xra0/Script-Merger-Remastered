#!/usr/bin/env python3
"""Static contract checks for Batch 067 merge replacement journal."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCE = "src/WitcherScriptMerger.Engine/Merging/BlobMergeUpdate.cs"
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
batch = (ROOT / "porting/batches/067.md").read_text(encoding="utf-8")

for contract in (
    "pub struct UpdateFile",
    "pub struct UpdateJournal",
    "pub fn workspace_path",
    "struct DesiredChanges",
    "fn read_expected",
    "fn settings_baseline",
    "fn cleanup_update_backups",
    "pub fn replace",
    "pub fn recover_update",
    "fn locate_with_folders",
):
    if contract not in transaction:
        raise SystemExit(f"FAIL: blob_merge_transaction.rs is missing {contract!r}")

for message in (
    "The saved merge changed; refresh before merging.",
    "An interrupted merge needs recovery.",
    "The saved merge already exists.",
    "A replacement needs a new merge identity.",
    "Load order changed; refresh before merging.",
    "The merge inventory changed.",
    "The merge inventory is not a planned input.",
    "Only a previously managed source can use its suppressed copy.",
    "The compiled output folder belongs to another mod.",
    "The replacement does not identify every previous output.",
    "Merged output changed during the merge: ",
    "An existing merge changed before adoption: ",
    "An unrelated merge owns ",
    "A source recovery copy changed: ",
    "An unrelated source backup already exists: ",
    "The saved merge changed during preparation.",
    "Merged output changed during preparation: ",
    "A merge input changed during replacement: ",
    "The merge replacement journal is too large.",
    "Invalid merge replacement journal: ",
    "Invalid merge replacement identity.",
    "Invalid merge replacement file.",
    "A changed file prevents automatic replacement recovery: ",
    "A replacement recovery copy is missing or changed.",
):
    if message not in transaction:
        raise SystemExit(f"FAIL: C# message {message!r} is missing")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 67:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 067")

row = r"BlobMergeUpdate\.cs` \| 480 \| Ported in batch 067"
if not re.search(row, remaining):
    raise SystemExit("FAIL: BlobMergeUpdate inventory row was not updated")

if "porting/batches/067.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 067")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 67:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-067.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 067 verifier")

for required in (
    "allowed-path set",
    "SettingsBaseline",
    "numbered before/after backups",
    "Two update tests",
    "971 tests",
    "RecoverInterrupted",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 067 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 067 static verification passed.")
print("Pinned reference, replace/recovery API, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
