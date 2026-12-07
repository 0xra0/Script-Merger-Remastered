#!/usr/bin/env python3
"""Static contract checks for Batch 089 blob merge preflight scan orchestrator."""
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

validation = (ROOT / "crates/smr-engine/src/blob_merge_preflight_scan.rs").read_text(encoding="utf-8")
preflight = ""
scope = ""
artifacts = ""
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/089.md").read_text(encoding="utf-8")

for contract in (
    "pub struct BlobMergePreflightScan",
    "pub struct ScanInputs",
    "pub fn scan(",
    "fn can_reuse(",
    "pub fn refresh(",
    "fn prepare_sources(",
    "pub fn prepare_execution(",
    "fn persist(",
    "pub fn inspect(",
    "fn inspect_uncached(",
    "fn plan_selection(",
    "fn plan_with_connected_sources(",
    "fn selection_context(",
    "fn connected_sources(",
    "fn check_output_paths(",
    "fn save_result_scope(",
    "fn setting_names(",
    "pub fn inspect_file(",
    "pub fn can_select(",
    "fn connected(",
    "pub fn guidance(",
    "pub fn report(",
    "pub fn is_inspection_error(",
):
    if contract not in validation:
        raise SystemExit(f"FAIL: blob_merge_preflight_scan.rs is missing {contract!r}")

for message in (
    "Load order is unavailable. Check the Game Documents and mod.io folders, then refresh.",
    "The selected source was not checked. Refresh conflicts before merging.",
    "Caches were cleared. Refresh conflicts before merging.",
    "The compiled merge was edited outside Script Merger. Preserve those changes before rebuilding it.",
    "An existing merge already owns {0}. Remove that merge before rebuilding.",
    "Mod.io sources are read-only and cannot be merged.",
):
    if message not in validation:
        raise SystemExit(f"FAIL: blob_merge_preflight_scan.rs is missing the C# message {message!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 88:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 089")

for row, marker in (
    (r"BlobMerging/BlobMergePreflight\\.cs` \\| 885 \\| Ported in batches 031 and 089", "BlobMergePreflight"),
):
    if not re.search(row, remaining):
        raise SystemExit(f"FAIL: {marker} inventory row was not updated")

if "porting/batches/089.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 089")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 88:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-089.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 089 verifier")

for required in (
    "BlobMergePreflightScan",
    "prepare_execution",
    "CanSelect",
    "LinkedBlobMergeGroup",
    "1075 tests",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 089 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 089 static verification passed.")
print("Pinned references, preflight-scan APIs, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
