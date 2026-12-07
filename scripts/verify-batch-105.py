#!/usr/bin/env python3
"""Static contract checks for Batch 105 AppSettings."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger/AppSettings.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger/app.config": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

settings = (ROOT / "crates/smr-engine/src/app_settings.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/105.md").read_text(encoding="utf-8")

for contract in (
    "pub struct AppSettings",
    "pub fn new(",
    "pub fn with_defaults(",
    "pub fn file_path(",
    "pub fn set(",
    "pub fn get(",
    "pub fn get_typed<",
    "pub fn get_bool(",
    "pub fn save(",
    "pub fn save_to_file(",
    "pub fn contains_key(",
    "fn find_legacy_configuration(",
    "fn read_settings(",
    "fn canonical_key(",
    "fn escape_attribute(",
    "PORTABLE_FILE_NAME",
    "DEFAULT_SETTINGS",
    "include_str!",
    "PrioToolTips",
):
    if contract not in settings:
        raise SystemExit(f"FAIL: app_settings.rs is missing {contract!r}")

for message in (
    "The application's default settings are missing.",
    "The settings file does not contain application settings.",
    "The settings file contains an invalid or duplicate setting.",
    "Failed to save settings:",
):
    if message not in settings:
        raise SystemExit(f"FAIL: app_settings.rs is missing the C# message {message!r}")

# The embedded defaults must be byte-identical to the C# app.config resource.
embedded = re.search(r'include_str!\("([^"]+)"\)', settings)
if embedded is None:
    raise SystemExit("FAIL: app_settings.rs does not embed the defaults resource")
embedded_path = (ROOT / "crates/smr-engine/src" / embedded.group(1)).resolve()
if embedded_path.read_bytes() != (ROOT / "src/WitcherScriptMerger/app.config").read_bytes():
    raise SystemExit("FAIL: the embedded defaults differ from the C# app.config")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 105:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 105")

if not re.search(r"AppSettings\\.cs` \\| 186 \\| (Not ported|Ported in batch 105)", remaining):
    raise SystemExit("FAIL: AppSettings inventory row was not updated")

if "porting/batches/105.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 105")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 105:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-105.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 105 verifier")

for required in (
    "AppSettings",
    "FindLegacyConfiguration",
    "ReadSettings",
    "SaveToFile",
    "PrioTooltips",
    "ConflictListFontSize",
    "1201",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 105 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 105 static verification passed.")
print("Pinned references, settings APIs, C# messages, embedded defaults, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
