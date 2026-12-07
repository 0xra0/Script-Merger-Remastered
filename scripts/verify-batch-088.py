#!/usr/bin/env python3
"""Static contract checks for Batch 088 script merge and mod folder rename services."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/Workflows/ScriptMergeService.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/Workflows/ModFolderRenameService.cs": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

validation = (ROOT / "crates/smr-engine/src/script_merge_service.rs").read_text(encoding="utf-8")
preflight = ""
scope = ""
artifacts = ""
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/088.md").read_text(encoding="utf-8")

for contract in (
    "pub struct ScriptMergePlan",
    "pub enum MergeWriteRefusalKind",
    "pub struct MergeWriteRefusal",
    "pub struct ScriptMergeRequest",
    "pub struct ScriptMergeService",
    "pub fn plan(",
    "pub fn find_write_refusal(",
    "pub fn can_start(",
    "pub fn prepare(",
    "pub fn apply(",
    "pub fn finish(",
    "fn failed_readiness(",
    "fn related_conflict_wrappers(",
):
    if contract not in validation:
        raise SystemExit(f"FAIL: script_merge_service.rs is missing {contract!r}")

for message in (
    "An update was interrupted. Close The Witcher 3 and refresh to recover the merge.",
    "Close The Witcher 3 before applying or restoring a merge.",
):
    if message not in validation:
        raise SystemExit(f"FAIL: script_merge_service.rs is missing the C# message {message!r}")

rename_service = (ROOT / "crates/smr-engine/src/mod_folder_rename_service.rs").read_text(encoding="utf-8")
for contract in (
    "pub struct ModFolderRenameResult",
    "pub fn rename(",
    "pub fn validate_requested_name(",
    "pub fn rename_directory(",
    "fn roll_back(",
):
    if contract not in rename_service:
        raise SystemExit(f"FAIL: mod_folder_rename_service.rs is missing {contract!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 88:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 088")

for row, marker in (
    (r"Workflows/ScriptMergeService\\.cs` \\| 215 \\| Ported in batch 088", "ScriptMergeService"),
    (r"FileIndex/ModFolderRenameService\\.cs` \\| 257 \\| Ported in batch 088", "ModFolderRenameService"),
):
    if not re.search(row, remaining):
        raise SystemExit(f"FAIL: {marker} inventory row was not updated")

if "porting/batches/088.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 088")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 88:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-088.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 088 verifier")

for required in (
    "ScriptMergeService",
    "ModFolderRenameService",
    "MergeWriteRefusalKind",
    "roll_back",
    "1068 tests",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 088 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 088 static verification passed.")
print("Pinned references, script-merge and rename-service APIs, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
