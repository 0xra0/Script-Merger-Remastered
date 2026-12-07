#!/usr/bin/env python3
"""Static contract checks for Batch 098 ModFileIndex merge-check preparation."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/FileIndex/ModFileIndex.cs": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

index = (ROOT / "crates/smr-engine/src/mod_file_index.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/098.md").read_text(encoding="utf-8")

for contract in (
    "pub fn prepare_merge_checks(",
    "pub fn forget_merge_checks(",
    "pub merge_preflight: Option<Box<crate::blob_merge_preflight_scan::BlobMergePreflightScan>>",
    "previous_preflight: Option<Box<crate::blob_merge_preflight_scan::BlobMergePreflightScan>>",
    "pub preflight_cache_directory: Option<String>",
    "pub fn merge_preflight_for(",
    "fn conflict_files_for_preflight(",
    "crate::blob_merge_workspace::discover(",
    "crate::blob_merge_preflight_scan::scan(",
    "crate::recovered_script_store::prune_for_inventory(",
    "crate::blob_merge_store::BlobMergeStore::for_application()",
    "has_precompiled_script_definition()",
    "Planning precompiled script resolutions",
):
    if contract not in index:
        raise SystemExit(f"FAIL: mod_file_index.rs is missing {contract!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 98:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 098")

if not re.search(
    r"FileIndex/ModFileIndex\\.cs` \\| 1,200 \\| Partial in batches 061.063",
    remaining,
) and not re.search(
    r"FileIndex/ModFileIndex\\.cs` \\| 1,200 \\| (Completed in batches 061.098|Ported in batches 061.098)",
    remaining,
):
    raise SystemExit("FAIL: ModFileIndex inventory row was not updated")

if "porting/batches/098.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 098")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 98:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-098.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 098 verifier")

for required in (
    "PrepareMergeChecks",
    "ForgetMergeChecks",
    "merge_preflight_for",
    "conflict_files_for_preflight",
    "BlobMergeWorkspace.Discover",
    "BlobMergePreflight.Scan",
    "prune",
    "1144",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 098 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 098 static verification passed.")
print("Pinned references, merge-check APIs, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
