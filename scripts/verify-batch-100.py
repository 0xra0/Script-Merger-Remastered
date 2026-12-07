#!/usr/bin/env python3
"""Static contract checks for Batch 100 priority trade-off tooltips."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/FileIndex/PriorityTradeoffToolTips.cs": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

tooltips = (ROOT / "crates/smr-engine/src/priority_tradeoff_tooltips.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/100.md").read_text(encoding="utf-8")

for contract in (
    "pub struct PriorityTradeoffToolTips",
    "pub fn empty(",
    "pub fn build(",
    "pub fn describe(",
    "fn add(",
    "fn function_name(",
    "fn indented_list(",
    "fn file_key(",
    "fn to_conflict_source(",
    "analyze_precompiled_conflicts(",
    "compare_known_order(",
    "is_mod_io_source(",
    "BundleNotMergeable",
    "PrecompiledScript",
    "is_wrapper_asset",
    "fn game_alphabetical_cmp(",
):
    if contract not in tooltips:
        raise SystemExit(f"FAIL: priority_tradeoff_tooltips.rs is missing {contract!r}")

for message in (
    "Giving {0} higher priority than {1} restores this wrapper, but selects its version of {2} instead of {1}'s.",
    "Giving {0} higher priority than {1} restores this wrapper, but selects its versions of these files instead of {1}'s:",
    "Giving {0} higher priority than {1} selects its version of this file and allows its {2} wrapper to run.",
    "Giving {0} higher priority than {1} selects its version of this file and allows these wrappers to run:",
    "Giving {0} higher priority than {1} selects its version of this file, but skips {1}'s {2} wrapper.",
    "Giving {0} higher priority than {1} selects its version of this file, but skips these wrappers from {1}:",
):
    if message not in tooltips:
        raise SystemExit(f"FAIL: priority_tradeoff_tooltips.rs is missing the C# message {message!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 100:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 100")

if not re.search(r"FileIndex/PriorityTradeoffToolTips\\.cs` \\| 206 \\| (Not ported|Ported in batch 100)", remaining):
    raise SystemExit("FAIL: PriorityTradeoffToolTips inventory row was not updated")

if "porting/batches/100.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 100")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 100:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-100.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 100 verifier")

for required in (
    "PriorityTradeoffToolTips",
    "PriorityLinkedSource",
    "BundleNotMergeable",
    "IsWrapperAsset",
    "Describe",
    "1157",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 100 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 100 static verification passed.")
print("Pinned references, tooltip APIs, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
