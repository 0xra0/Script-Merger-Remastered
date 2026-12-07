#!/usr/bin/env python3
"""Static contract checks for Batch 078 merge-output validation."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/BlobMerging/BlobMergePlanning.cs": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

validation = (ROOT / "crates/smr-engine/src/blob_merge_planning.rs").read_text(encoding="utf-8")
preflight = ""
scope = ""
artifacts = ""
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/078.md").read_text(encoding="utf-8")

for contract in (
    "pub struct WrapperConflictFile",
    "pub fn prepare_minimal_selection_loaded(",
    "pub fn wrappers_at_or_after_output_loaded(",
    "pub fn wrappers_at_or_after_output(",
    "pub fn compiled_function_paths(",
    "pub fn script_symbol_function(",
):
    if contract not in validation:
        raise SystemExit(f"FAIL: blob_merge_planning.rs is missing {contract!r}")

for message in (
    "Mod.io sources are read-only and cannot be merged.",
):
    if message not in validation:
        raise SystemExit(f"FAIL: blob_merge_planning.rs is missing the C# message {message!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 76:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 078")

if not re.search(r"BlobMergePlanning\.cs` \| 176 \| Ported in batches 020, 078 and 084", remaining):
    raise SystemExit("FAIL: BlobMergePlanning inventory row was not updated")

if "porting/batches/078.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 078")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 76:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-078.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 078 verifier")

for required in (
    "WrapperConflictFile",
    "wrappers_at_or_after_output_loaded",
    "RecoverAdditional",
    "Four tests",
    "1023 tests",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 078 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 078 static verification passed.")
print("Pinned reference, loaded-state planning APIs, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
