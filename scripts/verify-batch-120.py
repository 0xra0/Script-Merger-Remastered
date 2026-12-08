#!/usr/bin/env python3
"""Static contract checks for Batch 120 appearance wiring."""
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
batch = (ROOT / "porting/batches/120.md").read_text(encoding="utf-8")

for key in ("ColorTheme", "ConflictListFontSize", "StartWidth", "StartHeight", "AccentColor"):
    if f'"{key}"' not in screen:
        raise SystemExit(f"FAIL: settings_screen.rs does not edit {key!r}")
    if f'key="{key}"' not in config:
        raise SystemExit(f"FAIL: the key does not exist in app.config: {key!r}")

if "NUMERIC_KEYS" not in screen:
    raise SystemExit("FAIL: the numeric-key table is missing")
if not re.search(r"ColorTheme.*theme|set_visuals", main, re.S):
    raise SystemExit("FAIL: main.rs does not apply the theme")
if "egui::Visuals::light()" not in main:
    raise SystemExit("FAIL: the light theme is not applied")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 120:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 120")

if "porting/batches/120.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 120")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 120:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-120.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 120 verifier")

for required in (
    "ColorTheme",
    "1225",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 120 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 120 static verification passed.")
print("Appearance keys, live theme application, docs and installer hook are present.")
print("This does not replace cargo fmt/check/test or a manual UI run.")
