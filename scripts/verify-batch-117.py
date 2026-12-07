#!/usr/bin/env python3
"""Static contract checks for Batch 117 localization wiring."""
from __future__ import annotations

import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
localization = (ROOT / "crates/smr-app/src/localization.rs").read_text(encoding="utf-8")
main = (ROOT / "crates/smr-app/src/main.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/117.md").read_text(encoding="utf-8")

for contract in (
    "ui_text::prepare_language",
    "ui_text::set_language",
    "ui_text::available_languages",
    'settings.get("UiLanguage")',
    "LanguagePack::english()",
    "apply_setting(",
):
    if contract not in localization:
        raise SystemExit(f"FAIL: localization.rs is missing {contract!r}")

if "app.localization.apply_setting(app.settings.as_ref())" not in main:
    raise SystemExit("FAIL: the shell does not apply UiLanguage at startup")
if "self.localization.show(ui" not in main:
    raise SystemExit("FAIL: the Settings page does not show the language selector")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 117:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 117")

if "porting/batches/117.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 117")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 117:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-117.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 117 verifier")

for required in (
    "PrepareLanguage",
    "UiLanguage",
    "1225",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 117 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 117 static verification passed.")
print("Language activation, selector wiring, docs and installer hook are present.")
print("This does not replace cargo fmt/check/test or a manual UI run.")
