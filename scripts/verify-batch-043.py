#!/usr/bin/env python3
"""Static contract checks for Batch 043 compiled enum conflict analysis."""
from pathlib import Path
import hashlib
import re
import subprocess

ROOT = Path(__file__).resolve().parents[1]
REFERENCE = ROOT / "src/WitcherScriptMerger.Engine/FileIndex/EnumConflictAnalysis.cs"
EXPECTED_REFERENCE_SHA256 = "cbb07b3911ef5777a2a6f7b79ef37f30429f44b8f03da6369d3defdf0423ba08"
if hashlib.sha256(REFERENCE.read_bytes()).hexdigest() != EXPECTED_REFERENCE_SHA256:
    raise SystemExit("FAIL: pinned C# EnumConflictAnalysis.cs reference changed")

module = (ROOT / "crates/smr-engine/src/enum_conflict_analysis.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
cs_harness = (ROOT / "scripts/diff-csharp-harness/Harness.cs").read_text(encoding="utf-8")
rs_harness = (ROOT / "crates/smr-engine/examples/diff_harness.rs").read_text(encoding="utf-8")
diff_script = (ROOT / "scripts/verify-diff-csharp.sh").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/043.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")

for contract in (
    "pub type RsBlobEnumMember",
    "pub type RsBlobEnumDefinition",
    "pub struct EnumAddition",
    "pub struct EnumConflictSource",
    "pub struct EnumConflictFile",
    "pub fn added_members(",
    "pub fn enum_conflict_sources(",
    "pub fn has_report(",
    "pub fn report(",
    "i32::MAX",
    "setting.is_enabled == Some(false)",
    "candidate.compiled_value == member.compiled_value",
    'eq_ignore_ascii_case("Enums\\\\")',
):
    if contract not in module:
        raise SystemExit(f"FAIL: missing enum-conflict contract: {contract}")

if len(re.findall(r"#\[test\]", module)) < 20:
    raise SystemExit("FAIL: expected at least 20 enum-conflict regression tests")
if "pub mod enum_conflict_analysis;" not in lib:
    raise SystemExit("FAIL: enum_conflict_analysis module is not exported")
for export in (
    "calculate_enum_additions",
    "enum_conflict_sources",
    "has_enum_conflict_report",
    "build_enum_conflict_report",
    "EnumAddition",
    "EnumConflictFile",
    "EnumConflictSource",
):
    if export not in lib:
        raise SystemExit(f"FAIL: lib.rs is missing {export}")
if 'case "enum-conflicts"' not in cs_harness or '"enum-conflicts" =>' not in rs_harness:
    raise SystemExit("FAIL: C#/Rust enum-conflicts differential modes are not wired")
if "enum conflict analysis JSON" not in diff_script:
    raise SystemExit("FAIL: differential script does not compare enum conflict analysis")
current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
complete_count = re.search(r"Complete C# source counterparts:\*\* (\d+) of 252", status)
ported_count = re.search(r"Ported source files:\*\* (\d+)", remaining)
remaining_count = re.search(r"Not-yet-ported source files:\*\* (\d+)", remaining)
if (
    not current_batch
    or int(current_batch.group(1)) < 43
    or not complete_count
    or int(complete_count.group(1)) < 68
):
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 043 or a later batch")
if (
    not ported_count
    or int(ported_count.group(1)) < 68
    or not remaining_count
    or int(remaining_count.group(1)) > 174
):
    raise SystemExit("FAIL: remaining-port inventory counts are inconsistent")
if "EnumConflictAnalysis.cs` | 80 | Ported in batch 043" not in remaining:
    raise SystemExit("FAIL: inventory does not mark EnumConflictAnalysis as ported")
if "porting/batches/043.md" not in readme or "Batch notes:" not in porting:
    raise SystemExit("FAIL: Batch 043 documentation index is incomplete")
if "Twenty unit tests" not in batch or "StateKnown" not in batch:
    raise SystemExit("FAIL: batch note is missing test coverage or settings semantics")
if "EnableRsBlobSemanticAnalysis=true" not in diff_script:
    raise SystemExit("FAIL: C# differential build does not enable the semantic-analysis branch")
if "scripts/verify-batch-043.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 043 verifier")

subprocess.run(["bash", "-n", str(ROOT / "scripts/verify-diff-csharp.sh")], check=True)
subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 043 static verification passed.")
print("Pinned C# source, enum auto-value allocation, source filtering, collision detection, reports, 20 tests and C#/Rust differential harness are present.")
print("This does not replace cargo fmt/check/test or running scripts/verify-diff-csharp.sh with dotnet and cargo.")
