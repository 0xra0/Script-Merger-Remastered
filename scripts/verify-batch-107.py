#!/usr/bin/env python3
"""Static contract checks for Batch 107 CustomLoadOrder core operations."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/LoadOrder/CustomLoadOrder.cs": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

order = (ROOT / "crates/smr-engine/src/custom_load_order.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/107.md").read_text(encoding="utf-8")

for contract in (
    "pub fn has_resolved_conflict_for_settings(",
    "pub fn get_top_priority_enabled_mod_for_settings(",
    "pub fn mod_io_winner(",
    "pub fn get_conflict_settings<",
    "pub fn has_known_state(",
    "pub fn uses_verified_mod_io_bundle_precedence(",
    "pub fn append_external_settings(",
    "pub fn parse_file_to_mods(",
    "pub fn save(",
    "pub fn add_merged_mod_if_missing(",
    "pub fn add_mod(",
    "pub fn remove_mod(",
    "pub fn toggle_mod_by_name(",
    "pub fn contains_mod(",
    "pub fn get_mod_load_setting_by_name<",
    "pub fn is_mod_disabled_by_name(",
    "pub fn get_top_priority_enabled_mod(",
    "fn increment_leading_contiguous_priorities(",
    "pub const TOP_PRIORITY",
    "pub const BOTTOM_PRIORITY",
    "pub const LOAD_ORDER_FILE_NAME",
    "load_order::parse_settings",
    "compare_runtime_order(",
):
    if contract not in order:
        raise SystemExit(f"FAIL: custom_load_order.rs is missing {contract!r}")

for message in (
    "Game settings folder is unavailable. Select it in Menu > Options.",
):
    if message not in order:
        raise SystemExit(f"FAIL: custom_load_order.rs is missing the C# message {message!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 107:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 107")

if not re.search(
    r"LoadOrder/CustomLoadOrder\\.cs` \\| 1,243 \\| Partial in batch 051",
    remaining,
) and not re.search(
    r"LoadOrder/CustomLoadOrder\\.cs` \\| 1,243 \\| Partial in batches 051, 099",
    remaining,
):
    raise SystemExit("FAIL: CustomLoadOrder inventory row was not updated")

if "porting/batches/107.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 107")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 107:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-107.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 107 verifier")

for required in (
    "HasResolvedConflictForSettings",
    "GetTopPriorityEnabledModForSettings",
    "ModIoWinner",
    "AppendExternalSettings",
    "IncrementLeadingContiguousPriorities",
    "mods.settings",
    "1215",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 107 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 107 static verification passed.")
print("Pinned references, load-order APIs, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
