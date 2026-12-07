#!/usr/bin/env python3
"""Static contract checks for Batch 102 WccLite and WccTermsConsent."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger/Tools/WccLite.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger/Tools/WccTermsConsent.cs": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

wcc = (ROOT / "crates/smr-engine/src/wcc_lite.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/102.md").read_text(encoding="utf-8")

for contract in (
    "pub fn find_bundled_executable(",
    "pub fn resolve_executable(",
    "pub fn setting_path(",
    "pub fn is_w3_bundle(",
    "pub fn tool_arguments(",
    "pub fn pack_bundle(",
    "pub fn generate_metadata(",
    "pub fn run(",
    "pub fn try_validate_installation(",
    "pub fn ensure_accepted(",
    "pub fn ensure_accepted_at(",
    "pub fn has_matching_consent(",
    "pub fn save_consent(",
    "struct ConsentDocument",
    "pub struct WccPrompts",
    "-agreetoterms",
    "Wcc operation failed",
    "wcc_eula.rtf",
):
    if contract not in wcc:
        raise SystemExit(f"FAIL: wcc_lite.rs is missing {contract!r}")

for message in (
    "Can't find content directory to pack into bundle:",
    "The bundle packer exited without creating a non-empty blob0.bundle.",
    "The bundle packer exited without creating a non-empty metadata.store.",
    "Configure W3Bundle.exe or wcc_lite.exe in Menu > Dependency Locations, then retry.",
    "Select W3Bundle.exe or a Remastered-compatible wcc_lite.exe.",
    "The selected file must be named W3Bundle.exe or wcc_lite.exe.",
    "The selected WCC installation is incomplete because wcc_eula.rtf is not beside wcc_lite.exe.",
    "The CD Projekt RED WCC terms file is missing:",
    "Script Merger Remastered could not verify the WCC terms state.",
    "Your acceptance could not be saved to Script Merger Remastered's portable data folder. No WCC operation was started.",
):
    if message not in wcc:
        raise SystemExit(f"FAIL: wcc_lite.rs is missing the C# message {message!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 102:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 102")

for row, marker in (
    (r"Tools/WccLite\\.cs` \\| 232 \\| (Not ported|Ported in batch 102)", "WccLite"),
    (r"Tools/WccTermsConsent\\.cs` \\| 220 \\| (Not ported|Ported in batch 102)", "WccTermsConsent"),
):
    if not re.search(row, remaining):
        raise SystemExit(f"FAIL: {marker} inventory row was not updated")

if "porting/batches/102.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 102")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 102:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-102.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 102 verifier")

for required in (
    "WccLite",
    "WccTermsConsent",
    "resolve_executable",
    "ensure_accepted",
    "blob0.bundle",
    "metadata.store",
    "1173",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 102 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 102 static verification passed.")
print("Pinned references, tool APIs, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
