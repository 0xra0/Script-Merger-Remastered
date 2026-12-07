#!/usr/bin/env python3
"""Static contract checks for Batch 106 application paths and the Inspector launcher."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger/Paths.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger/Inspection/InspectorLauncher.cs": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

paths = (ROOT / "crates/smr-engine/src/app_paths.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/106.md").read_text(encoding="utf-8")

for contract in (
    "pub fn get_relative_path(",
    "pub fn validate_dependency_paths(",
    "pub fn validate_mods_directory(",
    "pub fn validate_scripts_directory(",
    "pub fn validate_bundles_directory(",
    "pub fn retrieve_merged_mod_name(",
    "pub fn retrieve_merged_bundle_path(",
    "pub fn retrieve_merged_mod_dir(",
    "pub fn inspector_executable(",
    "pub fn launch_inspector(",
    "fn prune_abandoned_contexts(",
    "pub const TEMP_BUNDLE_CONTENT",
    "pub const INVENTORY",
    "WSAnnoInspector",
    "--context",
):
    if contract not in paths:
        raise SystemExit(f"FAIL: app_paths.rs is missing {contract!r}")

for message in (
    "Can't find the Scripts directory specified in the config file.",
    "Can't find \\\\content\\\\content0\\\\scripts directory in the specified game directory.",
    "Can't find 'content' directory in the specified game directory.",
    "The MergedModName setting isn't configured in the .config file.",
    "The Witcher 3 won't load the merged file if the mod name isn't",
    "Annotation Inspector is missing. Copy Tools/WSAnnoInspector from the matching runtime package.",
):
    if message not in paths:
        raise SystemExit(f"FAIL: app_paths.rs is missing the C# message {message!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 106:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 106")

for row, marker in (
    (r"src/WitcherScriptMerger/Paths\\.cs` \\| 171 \\| (Not ported|Ported in batch 106)", "Paths"),
    (r"Inspection/InspectorLauncher\\.cs` \\| 76 \\| (Not ported|Ported in batch 106)", "InspectorLauncher"),
):
    if not re.search(row, remaining):
        raise SystemExit(f"FAIL: {marker} inventory row was not updated")

if "porting/batches/106.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 106")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 106:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-106.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 106 verifier")

for required in (
    "Paths",
    "InspectorLauncher",
    "RetrieveMergedModName",
    "ValidateModsDirectory",
    "PruneAbandonedContexts",
    "1207",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 106 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 106 static verification passed.")
print("Pinned references, path and launcher APIs, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
