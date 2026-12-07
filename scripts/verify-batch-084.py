#!/usr/bin/env python3
"""Static contract checks for Batch 084 inventory merge outputs and conflict resolution."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/BlobMerging/BlobMergePlanning.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/BlobMerging/BlobMergePlanCache.cs": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

validation = (ROOT / "crates/smr-engine/src/blob_merge_planning.rs").read_text(encoding="utf-8")
preflight = ""
scope = ""
artifacts = ""
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/084.md").read_text(encoding="utf-8")

for contract in (
    "pub fn plan(",
    "fn create_plan(",
    "fn body_comparison_request(",
    "fn save_execution_plan(",
    "fn plan_cache_context(",
    "fn components_independent(",
    "fn compose_plans(",
    "pub fn inspection_failure_message(",
    "pub fn prepare_minimal_selection_loaded(",
    "pub fn wrappers_at_or_after_output_loaded(",
):
    if contract not in validation:
        raise SystemExit(f"FAIL: blob_merge_planning.rs is missing {contract!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 76:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 084")

for row, marker in (
    (r"BlobMerging/BlobMergePlanning\\.cs` \\| 176 \\| Ported in batches 020, 078 and 084", "BlobMergePlanning"),
    (r"BlobMerging/BlobMergePlanCache\\.cs` \\| 252 \\| Ported in batches 025 and 084", "BlobMergePlanCache"),
):
    if not re.search(row, remaining):
        raise SystemExit(f"FAIL: {marker} inventory row was not updated")

if "porting/batches/084.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 084")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 76:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-084.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 084 verifier")

for required in (
    "plan_cache_context",
    "components_independent",
    "body_comparison_request",
    "Four tests",
    "1048 tests",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 084 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 084 static verification passed.")
print("Pinned references, saved-plan APIs, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
