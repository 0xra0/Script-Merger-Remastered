#!/usr/bin/env python3
"""Static contract checks for Batch 048 precompiled conflict reports."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCE = "src/WitcherScriptMerger.Engine/FileIndex/PrecompiledConflictReport.cs"
EXPECTED = "3661e3ebe1a17c8bbf0987714d743c768551e0e1a32a5ac097f4125a26f5226f"
actual = hashlib.sha256((ROOT / REFERENCE).read_bytes()).hexdigest()
if actual != EXPECTED:
    raise SystemExit(f"FAIL: pinned C# reference changed: {REFERENCE}")

manifest_lines = (ROOT / "porting/csharp-reference.sha256").read_text(encoding="utf-8").splitlines()
if f"{EXPECTED}  {REFERENCE}" not in manifest_lines:
    raise SystemExit("FAIL: PrecompiledConflictReport.cs is not pinned in the C# reference manifest")

module_path = ROOT / "crates/smr-engine/src/precompiled_conflict_report.rs"
module = module_path.read_text(encoding="utf-8")
descriptions = (ROOT / "crates/smr-engine/src/mod_file_descriptions.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/048.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")

for contract in (
    "pub struct PrecompiledConflictReportFile",
    "pub fn has_precompiled_conflict_report(",
    "pub fn format_precompiled_conflict_reports(",
    "fn blocked_groups(",
    "fn blocked_group_report(",
    "fn scoped_member_report(",
    "fn competing_versions_report(",
    "fn unavailable_guidance(",
    "fn ordered_names",
    "fn game_alphabetical_cmp(",
    "fn is_mod_io(",
    "merge_guidance",
    "blocking_enum",
):
    if contract not in module:
        raise SystemExit(f"FAIL: missing precompiled report contract: {contract}")

if len(re.findall(r"#\[test\]", module)) < 16:
    raise SystemExit("FAIL: expected at least 16 precompiled conflict report regression tests")
if len(re.findall(r"#\[test\]", descriptions)) < 8:
    raise SystemExit("FAIL: expected at least 8 ModFile semantic-description regression tests")
for contract in ("pub fn semantic_conflict_description(", "MissingXmlOverrideDescription", "has_wrapper_conflict", "has_precompiled_priority_conflict", "has_blob_loose_conflict"):
    if contract not in descriptions:
        raise SystemExit(f"FAIL: missing ModFile semantic-description contract: {contract}")
if "pub mod mod_file_descriptions;" not in lib:
    raise SystemExit("FAIL: mod_file_descriptions module is not exported")
if "semantic_conflict_description" not in lib or "ModFileDescriptionError" not in lib:
    raise SystemExit("FAIL: ModFile semantic-description API is not exported")
if "pub mod precompiled_conflict_report;" not in lib:
    raise SystemExit("FAIL: precompiled_conflict_report module is not exported")
for export in (
    "format_precompiled_conflict_reports",
    "has_precompiled_conflict_report",
    "PrecompiledConflictReportFile",
):
    if export not in lib:
        raise SystemExit(f"FAIL: lib.rs is missing {export}")
if not re.search(r"\*\*Current batch:\*\* (?:0*48|0*49|0*[5-9][0-9]|[1-9][0-9]{2})", status):
    raise SystemExit("FAIL: PORT_STATUS does not identify Batch 048 or a later batch")
if "PrecompiledConflictReport.cs` | 288 | Partial in batch 048" not in remaining and "PrecompiledConflictReport.cs` | 288 | Completed in batches 048 and 110" not in remaining:
    raise SystemExit("FAIL: remaining-port inventory does not identify the partial report port")
if "porting/batches/048.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 048")
range_match = re.search(r"porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not range_match or int(range_match.group(1)) < 48:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-048.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 048 verifier")
for required in (
    "blocked compiled wrappers",
    "bypassed loose-script changes",
    "scoped field/default conflicts",
    "competing compiled definitions",
    "Mod.io",
    "caller-supplied",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 048 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 048 static verification passed.")
print("Pinned PrecompiledConflictReport.cs, report grouping/formatting API, 24 regression tests, semantic descriptions, exports, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or running the C# differential harness.")
