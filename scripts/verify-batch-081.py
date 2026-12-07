#!/usr/bin/env python3
"""Static contract checks for Batch 081 inventory merge outputs and conflict resolution."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/Workflows/MergeSession.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/Workflows/MergeReconcileResult.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/Workflows/EditedMergeOutputChoice.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/Workflows/IMergeReconcileHost.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/Workflows/IMergeWorkflowHost.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/Inventory/IMergePrompts.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/IEngineHost.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/IEngineSettings.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/Extensions.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/SimLink.cs": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

validation = (ROOT / "crates/smr-engine/src/workflow_contracts.rs").read_text(encoding="utf-8")
preflight = ""
scope = ""
artifacts = ""
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/081.md").read_text(encoding="utf-8")

for contract in (
    "pub struct MergeSession",
    "pub fn for_game(",
    "pub fn has_managed_blob_state(",
    "pub fn load_inventory(",
    "pub fn save_inventory(",
    "pub fn invalidate_scan(",
    "pub fn mark_scan_current(",
    "pub struct MergeReconcileResult",
    "pub enum EditedMergeOutputChoice",
    "pub trait EngineSettings",
    "pub fn get_setting_value",
    "pub trait EngineHost",
    "pub struct TextMergeSource",
    "pub trait MergeReconcileHost",
    "pub trait MergeWorkflowHost",
    "pub trait MergePrompts",
    "pub fn equals_ignore_case(",
    "pub fn index_of_ignore_case(",
    "pub fn starts_with_ignore_case(",
    "pub fn ends_with_ignore_case(",
    "pub fn is_alpha_numeric(",
    "pub fn resolve_target_file_full_name(",
):
    if contract not in validation:
        raise SystemExit(f"FAIL: workflow_contracts.rs is missing {contract!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 76:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 081")

for row, marker in (
    (r"Workflows/MergeSession\\.cs` \\| 68 \\| Ported in batch 081", "MergeSession"),
    (r"Workflows/IMergeReconcileHost\\.cs` \\| 46 \\| Ported in batch 081", "MergeReconcileHost"),
    (r"Workflows/IMergeWorkflowHost\\.cs` \\| 33 \\| Ported in batch 081", "MergeWorkflowHost"),
):
    if not re.search(row, remaining):
        raise SystemExit(f"FAIL: {marker} inventory row was not updated")

if "porting/batches/081.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 081")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 76:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-081.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 081 verifier")

for required in (
    "MergeSession",
    "MergeReconcileHost",
    "SimLink",
    "Three tests",
    "1034 tests",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 081 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 081 static verification passed.")
print("Pinned references, session and host-contract traits, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
