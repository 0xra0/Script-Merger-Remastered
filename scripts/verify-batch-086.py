#!/usr/bin/env python3
"""Static contract checks for Batch 086 inventory merge outputs and conflict resolution."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeRemoval.cs": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

validation = (ROOT / "crates/smr-engine/src/blob_merge_removal.rs").read_text(encoding="utf-8")
preflight = ""
scope = ""
artifacts = ""
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/086.md").read_text(encoding="utf-8")

for contract in (
    "pub type ConfirmRemoval",
    "pub type DiscoverSources",
    "pub fn run(",
    "fn restore(",
    "pub fn group(",
    "pub fn output_path(",
    "pub fn linked_outputs(",
    "pub fn output_inputs(",
):
    if contract not in validation:
        raise SystemExit(f"FAIL: blob_merge_removal.rs is missing {contract!r}")

for message in (
    "Close The Witcher 3 before applying or restoring a merge.",
    "Merge removal was canceled.",
    "Other merge sources have changed. Refresh conflicts before removing this merge.",
    "Restoring original mod files and previous merges",
    "Updating recovered-script records",
):
    if message not in validation:
        raise SystemExit(f"FAIL: blob_merge_removal.rs is missing the C# message {message!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 76:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 086")

for row, marker in (
    (r"BlobMerging/BlobMergeRemoval\\.cs` \\| 252 \\| Ported in batches 070 and 086", "BlobMergeRemoval"),
):
    if not re.search(row, remaining):
        raise SystemExit(f"FAIL: {marker} inventory row was not updated")

if "porting/batches/086.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 086")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 76:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-086.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 086 verifier")

for required in (
    "ConfirmRemoval",
    "restore",
    "excluded_files",
    "Two tests",
    "1054 tests",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 086 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 086 static verification passed.")
print("Pinned reference, removal APIs, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
