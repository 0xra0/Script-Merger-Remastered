#!/usr/bin/env python3
"""Static contract checks for Batch 099 inspector launch snapshot."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/Inspection/InspectorLaunchContext.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/Inspection/InspectorLaunchSnapshot.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/LoadOrder/CustomLoadOrder.cs": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

launch = (ROOT / "crates/smr-engine/src/inspector_launch.rs").read_text(encoding="utf-8")
order = (ROOT / "crates/smr-engine/src/load_order.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/099.md").read_text(encoding="utf-8")

for contract in (
    "pub struct InspectorLaunchContext",
    "pub struct InspectorFolders",
    "pub struct InspectorMod",
    "pub struct InspectorSuppressedOriginal",
    "pub struct InspectorMerge",
    "pub struct InspectorSelection",
    "pub fn serialize(",
    "pub fn capture(",
    "pub fn source_identity(",
    "pub fn read_optional(",
    "pub fn child_folders(",
    "pub fn hash_bytes(",
    'serde(rename_all = "camelCase")',
    "read_applied(",
    "get_output_file(",
    "resolve_output(",
    "blob_merge_state_present",
):
    if contract not in launch:
        raise SystemExit(f"FAIL: inspector_launch.rs is missing {contract!r}")

for contract in (
    "pub fn parse_settings(",
    "settings are incomplete. 'Enabled' is required.",
    "Unrecognized setting or value for mod {0},on line:",
    "isn't within the valid range of 0 to 9999:",
    "isn't within the valid range of 0 or 1:",
    "Unrecognized setting for mod {0},on line:",
):
    if contract not in order:
        raise SystemExit(f"FAIL: load_order.rs is missing {contract!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 99:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 099")

for row, marker in (
    (r"Inspection/InspectorLaunchContext\\.cs` \\| 105 \\| (Not ported|Ported in batch 099)", "InspectorLaunchContext"),
    (r"Inspection/InspectorLaunchSnapshot\\.cs` \\| 195 \\| (Not ported|Ported in batch 099)", "InspectorLaunchSnapshot"),
):
    if not re.search(row, remaining):
        raise SystemExit(f"FAIL: {marker} inventory row was not updated")

if "porting/batches/099.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 099")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 99:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-099.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 099 verifier")

for required in (
    "InspectorLaunchContext",
    "InspectorLaunchRevision",
    "InspectorMerge",
    "parse_settings",
    "source_identity",
    "1151",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 099 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 099 static verification passed.")
print("Pinned references, launch-context APIs, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
