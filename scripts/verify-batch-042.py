#!/usr/bin/env python3
"""Static contract checks for Batch 042 precompiled conflict analysis."""
from pathlib import Path
import hashlib
import re
import subprocess

ROOT = Path(__file__).resolve().parents[1]
REFERENCE = ROOT / "src/WitcherScriptMerger.Engine/FileIndex/PrecompiledConflictAnalysis.cs"
EXPECTED_REFERENCE_SHA256 = "60fce09e4a74a52de3411f1470e8e034deb3687e21f5875d28ad040f32e34689"
if hashlib.sha256(REFERENCE.read_bytes()).hexdigest() != EXPECTED_REFERENCE_SHA256:
    raise SystemExit("FAIL: pinned C# PrecompiledConflictAnalysis.cs reference changed")

module = (ROOT / "crates/smr-engine/src/precompiled_conflict_analysis.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
cs_harness = (ROOT / "scripts/diff-csharp-harness/Harness.cs").read_text(encoding="utf-8")
rs_harness = (ROOT / "crates/smr-engine/examples/diff_harness.rs").read_text(encoding="utf-8")
diff_script = (ROOT / "scripts/verify-diff-csharp.sh").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/042.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")

for contract in (
    "pub struct PrecompiledConflictSource",
    "pub struct PrecompiledConflictAnalysis",
    "pub fn analyze_precompiled_conflicts(",
    "pub fn compare_known_order(",
    "pub fn is_mod_io_source(",
    "execution_order(&first_order, &second_order)",
    "blocked_loose_wrappers",
    "blocked_blob_wrappers",
    "compatible_blob_wrappers",
    "bypassed_loose_sources",
    "has_multiple_compiled_sources",
    "describe_source(",
):
    if contract not in module:
        raise SystemExit(f"FAIL: missing precompiled-conflict contract: {contract}")

if len(re.findall(r"#\[test\]", module)) < 24:
    raise SystemExit("FAIL: expected at least 24 precompiled-conflict regression tests")
if "pub mod precompiled_conflict_analysis;" not in lib:
    raise SystemExit("FAIL: precompiled_conflict_analysis module is not exported")
for export in (
    "analyze_precompiled_conflicts",
    "compare_precompiled_source_order",
    "is_precompiled_source_mod_io",
    "PrecompiledConflictAnalysis",
    "PrecompiledConflictSource",
):
    if export not in lib:
        raise SystemExit(f"FAIL: lib.rs is missing {export}")
if 'case "precompiled-conflicts"' not in cs_harness or '"precompiled-conflicts" =>' not in rs_harness:
    raise SystemExit("FAIL: C#/Rust precompiled-conflicts differential modes are not wired")
if "precompiled conflict analysis JSON" not in diff_script:
    raise SystemExit("FAIL: differential script does not compare precompiled conflict analysis")
current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
complete_count = re.search(r"Complete C# source counterparts:\*\* (\d+) of 252", status)
ported_count = re.search(r"Ported source files:\*\* (\d+)", remaining)
remaining_count = re.search(r"Not-yet-ported source files:\*\* (\d+)", remaining)
if (
    not current_batch
    or int(current_batch.group(1)) < 42
    or not complete_count
    or int(complete_count.group(1)) < 67
):
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 042 or a later batch")
if (
    not ported_count
    or int(ported_count.group(1)) < 67
    or not remaining_count
    or int(remaining_count.group(1)) > 175
):
    raise SystemExit("FAIL: remaining-port inventory counts are inconsistent")
if "PrecompiledConflictAnalysis.cs` | 148 | Ported in batch 042" not in remaining:
    raise SystemExit("FAIL: inventory does not mark PrecompiledConflictAnalysis as ported")
if "porting/batches/042.md" not in readme or "Batch notes:" not in porting:
    raise SystemExit("FAIL: Batch 042 documentation index is incomplete")
if "Twenty-four unit tests" not in batch or "Unknown settings do not select a winner" not in batch:
    raise SystemExit("FAIL: batch note is missing test coverage or load-order semantics")
if "scripts/verify-batch-042.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 042 verifier")

subprocess.run(["bash", "-n", str(ROOT / "scripts/verify-diff-csharp.sh")], check=True)
subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 042 static verification passed.")
print("Pinned C# source, source grouping, enablement, Mod.io execution order, wrapper conflict analysis, 24 tests and C#/Rust differential harness are present.")
print("This does not replace cargo fmt/check/test or running scripts/verify-diff-csharp.sh with dotnet and cargo.")
