#!/usr/bin/env python3
"""Static contract checks for Batch 060 Mod.io discovery."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = (
    "src/WitcherScriptMerger.Engine/FileIndex/ModIoDiscovery.cs",
    "src/WitcherScriptMerger.Engine/GameContent/GameSettingsLocation.cs",
)
manifest = (ROOT / "porting/csharp-reference.sha256").read_text(encoding="utf-8").splitlines()
for reference in REFERENCES:
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

discovery = (ROOT / "crates/smr-engine/src/mod_io_discovery.rs").read_text(encoding="utf-8")
location = (ROOT / "crates/smr-engine/src/game_settings_location.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/060.md").read_text(encoding="utf-8")

for contract in (
    "pub struct ModIoInstalledMod",
    "pub struct ModIoDiscovery",
    "pub enum ModIoPriorityError",
    "pub const ORIGIN_NAME",
    "pub fn discover(",
    "pub fn set_priority(",
    "pub fn resolve_default_storage_root",
    "pub fn resolve_game_storage_directory",
    "fn parse_object_entries",
    "\"8254\"",
    "metadata/state.json",
    "modioModsConfig.json",
    "script-merger-remastered-new",
):
    if contract not in discovery:
        raise SystemExit(f"FAIL: mod_io_discovery.rs is missing {contract!r}")

for contract in (
    "pub fn resolve",
    "pub fn directory_path",
    "pub fn file_path",
    "The Witcher 3",
):
    if contract not in location:
        raise SystemExit(f"FAIL: game_settings_location.rs is missing {contract!r}")

if "pub mod mod_io_discovery;" not in lib or "pub mod game_settings_location;" not in lib:
    raise SystemExit("FAIL: lib.rs does not export the Batch 060 modules")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 60:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 060")

ported = re.search(r"Ported source files:\*\* (\d+)", remaining)
left = re.search(r"Not-yet-ported source files:\*\* (\d+)", remaining)
if not ported or int(ported.group(1)) < 83 or not left or int(left.group(1)) > 153:
    raise SystemExit("FAIL: REMAINING-port source counts were not advanced")

for row in (
    "ModIoDiscovery.cs` | 398 | Ported in batch 060",
    "GameSettingsLocation.cs` | 30 | Ported in batch 060",
):
    if row not in remaining:
        raise SystemExit(f"FAIL: source inventory row was not updated: {row}")

if "porting/batches/060.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 060")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 60:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-060.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 060 verifier")

for required in (
    "ModIoDiscovery.cs",
    "state.json",
    "set_priority",
    "Seven Rust tests",
    "preserve_order",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 060 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 060 static verification passed.")
print("Pinned ModIoDiscovery.cs and GameSettingsLocation.cs, discovery and priority API, seven-plus-two tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
