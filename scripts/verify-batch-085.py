#!/usr/bin/env python3
"""Static contract checks for Batch 085 inventory merge outputs and conflict resolution."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeWorkflow.cs": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

validation = (ROOT / "crates/smr-engine/src/blob_merge_workflow.rs").read_text(encoding="utf-8")
preflight = ""
scope = ""
artifacts = ""
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/085.md").read_text(encoding="utf-8")

for contract in (
    "pub type TextMergeFn",
    "pub fn run(",
    "pub struct BlobMergeWorkflowError",
    "struct MergeRun",
    "fn execute(",
    "fn carry_over_saved_decisions(",
    "fn compare_changed_inputs(",
    "fn resolve_conflicts(",
    "fn resolve_conflict(",
    "fn keep_previous_edits(",
    "fn is_edited_output(",
    "fn keep_edited_file(",
    "fn original_text(",
    "fn build_and_apply(",
    "fn save_recovered_sources(",
    "fn compare(",
):
    if contract not in validation:
        raise SystemExit(f"FAIL: blob_merge_workflow.rs is missing {contract!r}")

for message in (
    "Close The Witcher 3 before applying or restoring a merge.",
    "The temporary merge directory already exists.",
    "The compiled merge was edited outside Script Merger. Preserve those changes before rebuilding it.",
):
    if message not in validation:
        raise SystemExit(f"FAIL: blob_merge_workflow.rs is missing the C# message {message!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 76:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 085")

for row, marker in (
    (r"BlobMerging/BlobMergeWorkflow\\.cs` \\| 434 \\| Ported in batch 085", "BlobMergeWorkflow"),
):
    if not re.search(row, remaining):
        raise SystemExit(f"FAIL: {marker} inventory row was not updated")

if "porting/batches/085.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 085")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 76:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-085.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 085 verifier")

for required in (
    "MergeRun",
    "KeepPreviousEdits",
    "BuildAndApply",
    "Four tests",
    "1052 tests",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 085 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 085 static verification passed.")
print("Pinned reference, workflow APIs, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
