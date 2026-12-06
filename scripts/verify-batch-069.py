#!/usr/bin/env python3
"""Static contract checks for Batch 069 merge recipe history."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCE = "src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeHistory.cs"
manifest = (ROOT / "porting/csharp-reference.sha256").read_text(encoding="utf-8").splitlines()
expected = next((line.split()[0] for line in manifest if line.endswith("  " + REFERENCE)), None)
if expected is None:
    raise SystemExit(f"FAIL: C# reference is not pinned: {REFERENCE}")
actual = hashlib.sha256((ROOT / REFERENCE).read_bytes()).hexdigest()
if actual != expected:
    raise SystemExit(f"FAIL: pinned C# reference changed: {REFERENCE}")

history = (ROOT / "crates/smr-engine/src/blob_merge_history.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/069.md").read_text(encoding="utf-8")

for contract in (
    "pub struct SavedMergeDecision",
    "pub struct SavedMergeFile",
    "pub struct BlobMergeHistory",
    "pub fn load(",
    "fn match_inputs",
    "fn source_hash_matches",
    "pub fn save(",
    "fn planned_file_inputs",
    "fn normalize_baseline",
    "pub fn find(",
    "Saved merged source changed or is missing: ",
    "Invalid saved merge source.",
):
    if contract not in history:
        raise SystemExit(f"FAIL: blob_merge_history.rs is missing {contract!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 69:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 069")

row = r"BlobMergeHistory\.cs` \| 310 \| Ported in batch 069"
if not re.search(row, remaining):
    raise SystemExit("FAIL: BlobMergeHistory inventory row was not updated")

if "porting/batches/069.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 069")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 69:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-069.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 069 verifier")

for required in (
    "match_inputs",
    "normalize_baseline",
    "merge keys",
    "Four tests",
    "982 tests",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 069 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 069 static verification passed.")
print("Pinned reference, history API, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
