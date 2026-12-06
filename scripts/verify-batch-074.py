#!/usr/bin/env python3
"""Static contract checks for Batch 074 FileIndex data-model bookkeeping."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/GameContent/GamePaths.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/GameContent/OfficialGameContent.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/Inventory/FileHash.cs": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/074.md").read_text(encoding="utf-8")

for module in ("game_paths.rs", "official_game_content.rs", "file_hash.rs"):
    if not (ROOT / "crates/smr-engine/src" / module).is_file():
        raise SystemExit(f"FAIL: missing {module}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 74:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 074")

for name in ("GamePaths", "OfficialGameContent", "FileHash"):
    if not re.search(rf"{name}\.cs` \| \d+ \| Ported in batch 074", remaining):
        raise SystemExit(f"FAIL: {name} inventory row was not updated")

if "porting/batches/074.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 074")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 74:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-074.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 074 verifier")

for required in ("80f56f7", "bookkeeping", "changes no code"):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 074 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 074 static verification passed.")
print("Pinned references verified; the WIP data-model port is now documented in the batch lineage.")
