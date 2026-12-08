#!/usr/bin/env python3
"""Static contract checks for Batch 119 shortcut-editor wiring."""
from __future__ import annotations

import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
shortcuts = (ROOT / "crates/smr-engine/src/keyboard_shortcuts.rs").read_text(encoding="utf-8")
screen = (ROOT / "crates/smr-app/src/shortcuts_screen.rs").read_text(encoding="utf-8")
main = (ROOT / "crates/smr-app/src/main.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/119.md").read_text(encoding="utf-8")

for contract in (
    "impl ShortcutSettings for ShortcutSettingsAdapter",
    "impl ShortcutSettings for ShortcutSettingsReader",
    "pub fn read_all(",
    "pub fn defaults()",
    "pub fn read_only_adapter(",
):
    if contract not in shortcuts:
        raise SystemExit(f"FAIL: keyboard_shortcuts.rs is missing {contract!r}")

for contract in (
    "keyboard_shortcuts::read_all",
    "keyboard_shortcuts::save(",
    "keyboard_shortcuts::display(",
    "keyboard_shortcuts::valid(",
    "keyboard_shortcuts::defaults()",
    "OPERATIONS",
    "Reset to defaults",
    "Save shortcuts",
    "Press a key",
):
    if contract not in screen:
        raise SystemExit(f"FAIL: shortcuts_screen.rs is missing {contract!r}")

if "self.shortcuts.show(ui" not in main:
    raise SystemExit("FAIL: main.rs does not show the shortcut editor")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 119:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 119")

if "porting/batches/119.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 119")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 119:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-119.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 119 verifier")

for required in (
    "ShortcutSettings",
    "24-operation",
    "1225",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 119 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 119 static verification passed.")
print("Adapters, editor wiring, docs and installer hook are present.")
print("This does not replace cargo fmt/check/test or a manual UI run.")
