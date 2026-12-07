#!/usr/bin/env python3
"""Static contract checks for Batch 101 KDiff3 and GameLauncher."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger/Tools/KDiff3.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger/Tools/GameLauncher.cs": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

tools = (ROOT / "crates/smr-engine/src/game_tools.rs").read_text(encoding="utf-8")
inventory = (ROOT / "crates/smr-engine/src/merge_inventory.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/101.md").read_text(encoding="utf-8")

for contract in (
    "pub fn run(",
    "pub fn build_arguments(",
    "pub struct KDiff3Prompts",
    "pub enum GameLaunch",
    "pub fn build_game_launch(",
    "pub fn launch_game(",
    "K_DIFF3_PATH_KEY",
    "STEAM_LAUNCH_URI",
    "steam://rungameid/292030",
    "CsvMergeInputs::prepare(",
    "restore_output_padding(",
    "have_equivalent_code(",
    "resolve_target_file_full_name(",
    "find_launcher_configuration(",
    "launcher-configuration.json",
):
    if contract not in tools:
        raise SystemExit(f"FAIL: game_tools.rs is missing {contract!r}")

for message in (
    "Can't find KDiff3 at this location:",
    "Missing KDiff3",
    "The Remastered game executable was not found.",
    "You are merging an updated mod file into a merge created with a previous version of the file.",
):
    if message not in tools:
        raise SystemExit(f"FAIL: game_tools.rs is missing the C# message {message!r}")

if 'pub is_outdated: bool' not in inventory:
    raise SystemExit("FAIL: InventoryFileHash is missing the is_outdated field")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 101:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 101")

for row, marker in (
    (r"Tools/KDiff3\\.cs` \\| 139 \\| (Not ported|Ported in batch 101)", "KDiff3"),
    (r"Tools/GameLauncher\\.cs` \\| 94 \\| (Not ported|Ported in batch 101)", "GameLauncher"),
):
    if not re.search(row, remaining):
        raise SystemExit(f"FAIL: {marker} inventory row was not updated")

if "porting/batches/101.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 101")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 101:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-101.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 101 verifier")

for required in (
    "KDiff3",
    "GameLauncher",
    "build_arguments",
    "tempbundlecontent",
    "IsOutdated",
    "steam://rungameid/292030",
    "1163",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 101 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 101 static verification passed.")
print("Pinned references, tool APIs, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
