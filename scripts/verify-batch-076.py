#!/usr/bin/env python3
"""Static contract checks for Batch 076 merge-output validation."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeValidation.cs": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

validation = (ROOT / "crates/smr-engine/src/blob_merge_validation.rs").read_text(encoding="utf-8")
artifacts = (ROOT / "crates/smr-engine/src/blob_merge_artifacts.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/076.md").read_text(encoding="utf-8")

for contract in (
    "pub struct BlobMergeValidationError",
    "pub struct SuccessfulBlobValidation",
    "pub fn validate(",
    "pub fn missing_loose_parents(",
    "pub fn native_syntax(",
    "fn read_outputs(",
    "fn parse_scripts(",
    "fn select_active_references(",
    "fn find_loose_duplicates(",
    "fn find_vanilla_enum_copies(",
    "fn compile_project(",
    "fn reference_modules(",
    "fn required_references(",
    "fn environment_key(",
    "fn prepare_environment(",
    "fn declaration_key(",
    "fn normal(",
    "fn relative(",
    "fn throw_errors(",
    "<merged-output>",
    "<merged-compiled>",
):
    if contract not in validation:
        raise SystemExit(f"FAIL: blob_merge_validation.rs is missing {contract!r}")

for contract in (
    "pub fn read_cached<",
    "pub fn write_cached",
):
    if contract not in artifacts:
        raise SystemExit(f"FAIL: blob_merge_artifacts.rs is missing {contract!r}")

for message in (
    "Merged scripts failed validation.",
    "Merged output changed before validation",
    "is also declared by the merged scripts. Its original loose file is still active.",
    "is duplicated outside its original file",
    "omits its base class",
    "The game cannot read exponent-form numbers in loose scripts. Use a decimal number.",
    "The last switch branch is empty. The game requires a statement such as break;.",
    "The game cannot add an event through a loose-script annotation. This declaration requires compiled output.",
):
    if message not in validation:
        raise SystemExit(f"FAIL: blob_merge_validation.rs is missing the C# message {message!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 76:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 076")

if not re.search(r"BlobMergeValidation\.cs` \| 431 \| Ported in batch 076", remaining):
    raise SystemExit("FAIL: BlobMergeValidation inventory row was not updated")

if "porting/batches/076.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 076")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 76:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-076.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 076 verifier")

for required in (
    "V001",
    "V006",
    "native_syntax",
    "Four tests",
    "1011 tests",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 076 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 076 static verification passed.")
print("Pinned reference, validation API, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
