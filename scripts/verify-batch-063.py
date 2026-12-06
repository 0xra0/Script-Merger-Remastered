#!/usr/bin/env python3
"""Static contract checks for Batch 063 semantic index phases."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCE = "src/WitcherScriptMerger.Engine/FileIndex/ModFileIndex.cs"
manifest = (ROOT / "porting/csharp-reference.sha256").read_text(encoding="utf-8").splitlines()
expected = next((line.split()[0] for line in manifest if line.endswith("  " + REFERENCE)), None)
if expected is None:
    raise SystemExit(f"FAIL: C# reference is not pinned: {REFERENCE}")
actual = hashlib.sha256((ROOT / REFERENCE).read_bytes()).hexdigest()
if actual != expected:
    raise SystemExit(f"FAIL: pinned C# reference changed: {REFERENCE}")

index = (ROOT / "crates/smr-engine/src/mod_file_index.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/063.md").read_text(encoding="utf-8")

for contract in (
    "pub semantic_analysis: bool",
    "fn read_loose_script_symbols",
    "fn read_blob_symbols",
    "fn read_vanilla_symbols",
    "fn add_loose_script_symbols",
    "fn get_or_add_semantic_source",
    "fn add_enum_additions",
    "fn read_dependency_baseline",
    "fn resolve_scoped_member_types_pass",
    "pub fn dependency_warnings",
    "pub fn dependency_baseline_ready",
    "fn ensure_rsblob_cache",
    "was skipped",
    "Vanilla script declarations are unavailable",
):
    if contract not in index:
        raise SystemExit(f"FAIL: mod_file_index.rs is missing {contract!r}")

if "compile_directory" not in index:
    raise SystemExit("FAIL: the semantic tests do not compile real .rsblob bytes")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 63:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 063")

mod_file_row = re.search(r"ModFileIndex\.cs` \| 1,200 \| Partial in batches 061–063", remaining)
if mod_file_row is None:
    raise SystemExit("FAIL: ModFileIndex inventory row was not updated")

if "porting/batches/063.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 063")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 63:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-063.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 063 verifier")

for required in (
    "ReadLooseScriptSymbols",
    "ReadBlobSymbols",
    "ReadDependencyBaseline",
    "AddEnumAdditions",
    "mark_vanilla_equivalent",
    "PrepareMergeChecks",
    "Three Rust tests",
    "841 loose script symbols",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 063 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 063 static verification passed.")
print("Pinned ModFileIndex.cs, semantic phase API, dependency baseline, three compiler-backed tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
