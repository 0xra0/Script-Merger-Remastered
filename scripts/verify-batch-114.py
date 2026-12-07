#!/usr/bin/env python3
"""Static contract checks for Batch 114 app-shell wiring."""
from __future__ import annotations

import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
screen = (ROOT / "crates/smr-app/src/settings_screen.rs").read_text(encoding="utf-8")
main = (ROOT / "crates/smr-app/src/main.rs").read_text(encoding="utf-8")
config = (ROOT / "src/WitcherScriptMerger/app.config").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/114.md").read_text(encoding="utf-8")

TEXT_KEYS = (
    "GameDirectory",
    "ModIoDirectory",
    "GameSettingsDirectory",
    "ModsDirectory",
    "IgnoreModNames",
    "MergedModName",
    "KDiff3Path",
    "WccLitePath",
    "UiLanguage",
)
BOOL_KEYS = (
    "CollapseIdenticalConflicts",
    "CollapseCustomLoadOrder",
    "CollapseNotMergeable",
    "ReviewEachMerge",
    "ReportAfterMerge",
    "ReportAfterPack",
    "AutoCreateScriptMerges",
    "AutoDeleteOldMerges",
    "AutoOverwriteOldMerges",
    "AutoSkipKDiff3InfoDialogs",
    "AutoExit",
    "CheckForApplicationUpdates",
    "RanThroughVortex",
    "StartMaximized",
)

for key in TEXT_KEYS + BOOL_KEYS:
    if f'"{key}"' not in screen:
        raise SystemExit(f"FAIL: settings_screen.rs does not edit {key!r}")
    if f'key="{key}"' not in config:
        raise SystemExit(f"FAIL: the key does not exist in app.config: {key!r}")

for contract in (".save()", "draft.set(", "draft.get_bool(", "Discard changes"):
    if contract not in screen:
        raise SystemExit(f"FAIL: settings_screen.rs is missing {contract!r}")

if not re.search(r"Page::Settings\s*=>\s*\{?\s*self\s*\n?\s*\.settings_screen\s*\n?\s*\.show\(ui", main):
    raise SystemExit("FAIL: main.rs does not route the Settings page to the screen")
if 'Page::Settings => self.show_settings(ui)' in main:
    raise SystemExit("FAIL: the Settings page still shows the placeholder")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 114:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 114")

if "porting/batches/114.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 114")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 114:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-114.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 114 verifier")

for required in (
    "AppSettings",
    "draft",
    "1225",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 114 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 114 static verification passed.")
print("Settings keys, draft/save flow, docs and installer hook are present.")
print("This does not replace cargo fmt/check/test or a manual UI run.")
