#!/usr/bin/env python3
"""Static contract checks for Batch 068 recovery scan and log."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/BlobMerging/DisabledScriptRecoveryScan.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeValidationLog.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/BlobMerging/LoadedBlobMerge.cs": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

scan = (ROOT / "crates/smr-engine/src/disabled_script_recovery_scan.rs").read_text(encoding="utf-8")
log = (ROOT / "crates/smr-engine/src/blob_merge_validation_log.rs").read_text(encoding="utf-8")
loaded = (ROOT / "crates/smr-engine/src/loaded_blob_merge.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/068.md").read_text(encoding="utf-8")

for contract in (
    "pub struct DisabledScriptRecovery",
    "pub fn find(",
    "fn is_disabled_copy",
    "fn collect_disabled_scripts",
    "More than one folder matches ",
    "Disabled scripts were kept because their merge recovery information is missing.",
    "An active script already exists. The unclaimed disabled copy was kept: ",
    "Disabled scripts could not be reconciled: ",
):
    if contract not in scan:
        raise SystemExit(f"FAIL: disabled_script_recovery_scan.rs is missing {contract!r}")

for contract in (
    "pub const MAXIMUM_BYTES",
    "pub fn default_path",
    "pub fn record(",
    "[Further diagnostics omitted from the log.]",
    "Blob merge validation failed",
    "Details were saved to ",
    "The log could not be written: ",
):
    if contract not in log:
        raise SystemExit(f"FAIL: blob_merge_validation_log.rs is missing {contract!r}")

for contract in (
    "pub struct LoadedBlobMerge",
    "pub fn read_path(&self",
    "pub loose_mod_name: String",
    "pub planning_cache: BlobPlanningCache",
    "pub retained_adoptions: Vec<InventoryMerge>",
    "pub excluded_source_files: HashSet<String>",
):
    if contract not in loaded:
        raise SystemExit(f"FAIL: loaded_blob_merge.rs is missing {contract!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 68:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 068")

for row, marker in (
    (r"BlobMergeValidationLog\.cs` \| 42 \| Ported in batch 068", "BlobMergeValidationLog"),
    (r"DisabledScriptRecoveryScan\.cs` \| 89 \| Ported in batch 068", "DisabledScriptRecoveryScan"),
    (r"LoadedBlobMerge\.cs` \| 43 \| Ported in batch 068", "LoadedBlobMerge"),
):
    if not re.search(row, remaining):
        raise SystemExit(f"FAIL: {marker} inventory row was not updated")

if "porting/batches/068.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 068")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 68:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-068.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 068 verifier")

for required in (
    "Three recovery-scan tests",
    "UTC",
    "ReadPath",
    "978 tests",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 068 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 068 static verification passed.")
print("Pinned references, scan/log/record APIs, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
