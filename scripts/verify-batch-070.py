#!/usr/bin/env python3
"""Static contract checks for Batch 070 placement and removal grouping."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/BlobMerging/CompiledOutputPlacement.cs": "porting/csharp-reference.sha256",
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

placement = (ROOT / "crates/smr-engine/src/compiled_output_placement.rs").read_text(encoding="utf-8")
removal = (ROOT / "crates/smr-engine/src/blob_merge_removal.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/070.md").read_text(encoding="utf-8")

for contract in (
    "pub fn priority(",
    "pub fn for_merge(",
    "fn previous_compiled_mod",
    "pub fn choose(",
    "fn is_output_consumer",
    "fn candidate_names(",
    "fn candidate_priorities(",
    "pub fn settings_for(",
    "No compiled-output priority satisfies the current dependencies",
    "Load-order entries already exist for the merged output",
):
    if contract not in placement:
        raise SystemExit(f"FAIL: compiled_output_placement.rs is missing {contract!r}")

for contract in (
    "pub fn read_files(",
    "pub fn output_inputs(",
    "pub struct OwnershipGraph",
    "pub fn select(&self",
    "pub fn group(",
    "pub fn output_path(",
    "pub fn linked_outputs(",
    "Saved merge ownership changed or is missing.",
):
    if contract not in removal:
        raise SystemExit(f"FAIL: blob_merge_removal.rs is missing {contract!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 70:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 070")

for row, marker in (
    (r"CompiledOutputPlacement\.cs` \| 212 \| Ported in batch 070", "CompiledOutputPlacement"),
    (r"BlobMergeRemoval\.cs` \| 252 \| (Partial in batch 070|Ported in batches 070 and 086)", "BlobMergeRemoval"),
):
    if not re.search(row, remaining):
        raise SystemExit(f"FAIL: {marker} inventory row was not updated")

if "porting/batches/070.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 070")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 70:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-070.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 070 verifier")

for required in (
    "provider-prefix expansion",
    "path compression",
    "Five placement tests",
    "990 tests",
    "BlobMergeWorkflow",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 070 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 070 static verification passed.")
print("Pinned references, placement and removal APIs, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
