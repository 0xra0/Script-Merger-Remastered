#!/usr/bin/env python3
"""Static contract checks for Batch 111 app-shell wiring."""
from __future__ import annotations

import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
screen = (ROOT / "crates/smr-app/src/mods_screen.rs").read_text(encoding="utf-8")
main = (ROOT / "crates/smr-app/src/main.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/111.md").read_text(encoding="utf-8")

for contract in (
    "AppSettings::new(",
    "app_paths::validate_mods_directory",
    "GamePaths::from_parts(",
    "ModFileIndex::new(None)",
    "ScanSettings {",
    "custom_load_order::parse_file_to_mods",
    "custom_load_order::save(",
    "game_settings_location::directory_path(",
    "ScanProgress",
):
    if contract not in screen:
        raise SystemExit(f"FAIL: mods_screen.rs is missing {contract!r}")

if "mod mods_screen;" not in main or "self.mods.show(ui)" not in main:
    raise SystemExit("FAIL: main.rs does not route the Mods page to the screen")
if 'Page::Mods => self.show_not_yet_ported' in main:
    raise SystemExit("FAIL: the Mods page still shows the placeholder")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 111:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 111")

if "porting/batches/111.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 111")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 111:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-111.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 111 verifier")

for required in (
    "AppSettings",
    "ModFileIndex",
    "mods.settings",
    "1225",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 111 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 111 static verification passed.")
print("Screen wiring, engine call sites, docs and installer hook are present.")
print("This does not replace cargo fmt/check/test or a manual UI run.")
