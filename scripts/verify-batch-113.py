#!/usr/bin/env python3
"""Static contract checks for Batch 113 app-shell wiring."""
from __future__ import annotations

import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
screen = (ROOT / "crates/smr-app/src/tools_screen.rs").read_text(encoding="utf-8")
mods = (ROOT / "crates/smr-app/src/mods_screen.rs").read_text(encoding="utf-8")
main = (ROOT / "crates/smr-app/src/main.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/113.md").read_text(encoding="utf-8")

for contract in (
    "game_tools::launch_game",
    "wcc_lite::find_bundled_executable",
    "wcc_lite::try_validate_installation",
    "game_tools::K_DIFF3_PATH_KEY",
    "wcc_lite::W_CC_LITE_PATH_KEY",
):
    if contract not in screen:
        raise SystemExit(f"FAIL: tools_screen.rs is missing {contract!r}")

if "AppSettings" in mods and "settings: Option<AppSettings>," in mods:
    raise SystemExit("FAIL: ModsScreen still owns its own AppSettings")
if "settings: Option<AppSettings>," not in main:
    raise SystemExit("FAIL: SmrApp does not own the shared AppSettings")
if "Page::Tools => self.tools.show(ui" not in main:
    raise SystemExit("FAIL: main.rs does not route the Tools page to the screen")
if 'Page::Tools => self.show_not_yet_ported' in main:
    raise SystemExit("FAIL: the Tools page still shows the placeholder")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 113:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 113")

if "porting/batches/113.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 113")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 113:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-113.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 113 verifier")

for required in (
    "launch_game",
    "try_validate_installation",
    "AppSettings",
    "1225",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 113 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 113 static verification passed.")
print("Screen wiring, tool call sites, shared settings, docs and installer hook are present.")
print("This does not replace cargo fmt/check/test or a manual UI run.")
