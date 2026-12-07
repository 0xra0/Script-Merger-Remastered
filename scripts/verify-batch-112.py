#!/usr/bin/env python3
"""Static contract checks for Batch 112 conflict-screen wiring."""
from __future__ import annotations

import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
screen = (ROOT / "crates/smr-app/src/conflicts_screen.rs").read_text(encoding="utf-8")
state = (ROOT / "crates/smr-app/src/scan_state.rs").read_text(encoding="utf-8")
mods = (ROOT / "crates/smr-app/src/mods_screen.rs").read_text(encoding="utf-8")
main = (ROOT / "crates/smr-app/src/main.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/112.md").read_text(encoding="utf-8")

for contract in (
    "conflict_search::find_mod_matches",
    "conflict_search::find_file_matches",
    "scan.conflict_files()",
    "category_definition().display_name()",
    "conflict_analysis()",
):
    if contract not in screen:
        raise SystemExit(f"FAIL: conflicts_screen.rs is missing {contract!r}")

for contract in ("pub struct ScanState", "pub fn conflict_files"):
    if contract not in state:
        raise SystemExit(f"FAIL: scan_state.rs is missing {contract!r}")

if "&mut ScanState" not in mods:
    raise SystemExit("FAIL: ModsScreen does not take the shared scan state")
if "Page::Conflicts => self.conflicts.show(ui, &self.scan)" not in main:
    raise SystemExit("FAIL: main.rs does not route the Conflicts page to the screen")
if 'Page::Conflicts => self.show_not_yet_ported' in main:
    raise SystemExit("FAIL: the Conflicts page still shows the placeholder")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 112:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 112")

if "porting/batches/112.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 112")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 112:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-112.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 112 verifier")

for required in (
    "ScanState",
    "conflict_search",
    "conflict_analysis",
    "1225",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 112 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 112 static verification passed.")
print("Screen wiring, shared scan state, docs and installer hook are present.")
print("This does not replace cargo fmt/check/test or a manual UI run.")
