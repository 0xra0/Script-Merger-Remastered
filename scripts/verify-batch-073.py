#!/usr/bin/env python3
"""Static contract checks for Batch 073 ignored conflict persistence."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCE = "src/WitcherScriptMerger.Engine/Conflicts/IgnoredConflictStore.cs"
manifest = (ROOT / "porting/csharp-reference.sha256").read_text(encoding="utf-8").splitlines()
expected = next((line.split()[0] for line in manifest if line.endswith("  " + REFERENCE)), None)
if expected is None:
    raise SystemExit(f"FAIL: C# reference is not pinned: {REFERENCE}")
actual = hashlib.sha256((ROOT / REFERENCE).read_bytes()).hexdigest()
if actual != expected:
    raise SystemExit(f"FAIL: pinned C# reference changed: {REFERENCE}")

module = (ROOT / "crates/smr-engine/src/ignored_conflict_store.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/073.md").read_text(encoding="utf-8")

for contract in (
    "pub struct IgnoredSnapshot",
    "pub struct IgnoredDocument",
    "pub struct IgnoredConflictStore",
    "pub fn load(",
    "pub fn store_path(",
    "pub fn key_for(",
    "pub fn is_permanent(",
    "pub fn ignore_until_changed(",
    "pub fn evaluate(",
    "pub fn restore(",
    "pub fn add_permanent_rules(",
    "pub fn remove_permanent_rules(",
    "pub fn normalize_rule(",
    "pub fn matches_rule(",
    "pub fn matches_wildcard(",
    "Enter a filename or relative path, optionally using * and ?",
    "The existing file was left untouched.",
    "The ignore file has an unsupported or incomplete format.",
):
    if contract not in module:
        raise SystemExit(f"FAIL: ignored_conflict_store.rs is missing {contract!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 73:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 073")

row = r"IgnoredConflictStore\.cs` \| 256 \| Ported in batch 073"
if not re.search(row, remaining):
    raise SystemExit("FAIL: IgnoredConflictStore inventory row was not updated")

if "porting/batches/073.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 073")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 73:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-073.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 073 verifier")

for required in ("permanent wildcard rules", "Five tests", "1002 tests"):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 073 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 073 static verification passed.")
print("Pinned reference, store API, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
