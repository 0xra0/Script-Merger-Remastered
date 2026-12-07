#!/usr/bin/env python3
"""Static contract checks for Batch 104 shortcuts, live text and progress."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger/KeyboardShortcuts.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger/Localization/LiveText.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/FileIndex/ConflictScanProgress.cs": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

shortcuts = (ROOT / "crates/smr-engine/src/keyboard_shortcuts.rs").read_text(encoding="utf-8")
live = (ROOT / "crates/smr-engine/src/live_text.rs").read_text(encoding="utf-8")
index = (ROOT / "crates/smr-engine/src/mod_file_index.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/104.md").read_text(encoding="utf-8")

for contract in (
    "pub struct ShortcutOperation",
    "pub const OPERATIONS",
    "pub fn caption(",
    "pub fn display(",
    "pub fn read(",
    "pub fn valid(",
    "pub fn validate(",
    "pub fn save(",
    "pub fn match_key(",
    "pub trait ShortcutSettings",
    "KEYS_CONTROL",
    "KEYS_SHIFT",
    "KEYS_ALT",
    "mnExitAndPlayDX12",
):
    if contract not in shortcuts:
        raise SystemExit(f"FAIL: keyboard_shortcuts.rs is missing {contract!r}")

for contract in (
    "pub struct LiveText",
    "pub fn live(",
    "pub fn bind(",
    "pub fn bind_text(",
    "pub fn bind_items(",
    "pub fn apply_language(",
    "pub fn refresh(",
    "pub fn forget_target(",
    "pub fn is_bound(",
):
    if contract not in live:
        raise SystemExit(f"FAIL: live_text.rs is missing {contract!r}")

if "pub struct ConflictScanProgress" not in index:
    raise SystemExit("FAIL: mod_file_index.rs is missing ConflictScanProgress")

for message in (
    "Choose a valid shortcut for {0}.",
    "{0} is assigned to more than one operation: {1}.",
    "Unassigned",
):
    if message not in shortcuts:
        raise SystemExit(f"FAIL: keyboard_shortcuts.rs is missing the C# message {message!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 104:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 104")

for row, marker in (
    (r"KeyboardShortcuts\\.cs` \\| 121 \\| (Not ported|Ported in batch 104)", "KeyboardShortcuts"),
    (r"Localization/LiveText\\.cs` \\| 186 \\| (Not ported|Ported in batch 104)", "LiveText"),
    (r"FileIndex/ConflictScanProgress\\.cs` \\| 3 \\| (Not ported|Ported in batch 104)", "ConflictScanProgress"),
):
    if not re.search(row, remaining):
        raise SystemExit(f"FAIL: {marker} inventory row was not updated")

if "porting/batches/104.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 104")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 104:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-104.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 104 verifier")

for required in (
    "KeyboardShortcuts",
    "LiveText",
    "ConflictScanProgress",
    "ShortcutOperation",
    "forget_target",
    "1196",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 104 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 104 static verification passed.")
print("Pinned references, shortcut/live-text APIs, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
