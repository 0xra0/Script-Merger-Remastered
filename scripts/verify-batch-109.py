#!/usr/bin/env python3
"""Static contract checks for Batch 109 GameXmlReader recovery."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCE = "src/WitcherScriptMerger.Engine/Tools/GameXmlReader.cs"
manifest = (ROOT / "porting/csharp-reference.sha256").read_text(encoding="utf-8").splitlines()
expected = next((line.split()[0] for line in manifest if line.endswith("  " + REFERENCE)), None)
if expected is None:
    raise SystemExit(f"FAIL: C# reference is not pinned: {REFERENCE}")
actual = hashlib.sha256((ROOT / REFERENCE).read_bytes()).hexdigest()
if actual != expected:
    raise SystemExit(f"FAIL: pinned C# reference changed: {REFERENCE}")

reader = (ROOT / "crates/smr-engine/src/game_xml_reader.rs").read_text(encoding="utf-8")
coverage = (ROOT / "crates/smr-engine/src/xml_coverage.rs").read_text(encoding="utf-8")
override_reader = (ROOT / "crates/smr-engine/src/xml_override_reader.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/109.md").read_text(encoding="utf-8")

for contract in (
    "pub const RECOVERY_LIMIT",
    "pub fn load<T, E>(",
    "retain_first_stackable(",
    "RECOVERY_LIMIT.min(maximum.saturating_mul(4) + 1024)",
):
    if contract not in reader:
        raise SystemExit(f"FAIL: game_xml_reader.rs is missing {contract!r}")

if "crate::game_xml_reader::load(" not in coverage:
    raise SystemExit("FAIL: xml_coverage does not route through game_xml_reader::load")
if "crate::game_xml_reader::load(" not in override_reader:
    raise SystemExit("FAIL: xml_override_reader does not route through game_xml_reader::load")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 109:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 109")

if not re.search(r"Tools/GameXmlReader\.cs` \| 102 \| .*(109|Completed)", remaining):
    raise SystemExit("FAIL: GameXmlReader inventory row was not updated")

if "porting/batches/109.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 109")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 109:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-109.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 109 verifier")

for required in (
    "GameXmlReader",
    "RetainFirstStackable",
    "RECOVERY_LIMIT",
    "1224",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 109 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 109 static verification passed.")
print("Pinned reference, recovery orchestration, wiring, tests, docs and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
