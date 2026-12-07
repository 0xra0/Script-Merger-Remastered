#!/usr/bin/env python3
"""Static contract checks for Batch 047 ModFile conflict aggregation."""
from pathlib import Path
import hashlib
import re
import subprocess

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/FileIndex/ModFile.cs": "e29343818299b886bfc9689cca618e12369c762febdc17cffd6431d52ac7a708",
    "src/WitcherScriptMerger.Engine/Inventory/FileHash.cs": "d68439c234c1781414ba3f147de5914dfd91ae09514115e098b18861265e0bff",
    "src/WitcherScriptMerger.Engine/FileIndex/PrecompiledConflictAnalysis.cs": "60fce09e4a74a52de3411f1470e8e034deb3687e21f5875d28ad040f32e34689",
    "src/WitcherScriptMerger.Engine/FileIndex/EnumConflictAnalysis.cs": "cbb07b3911ef5777a2a6f7b79ef37f30429f44b8f03da6369d3defdf0423ba08",
    "src/WitcherScriptMerger.Engine/FileIndex/ScopedScriptMember.cs": "04261a90b449363f86488bc3db815a0f8bd7847ab41c33b7040e636c15086f62",
    "src/WitcherScriptMerger.Engine/LoadOrder/ModLoadSetting.cs": "19fba302b815643f69d5241b3f103c3cb9ca1d03caad7376e4397a359e5cba94",
    "src/WitcherScriptMerger.Engine/FileIndex/ScriptSymbolKind.cs": "b86db7154922b83afc850147810ce4ee2550e7aaa1c5f0dc1fd2e3af7c96810c",
}
for relative, expected in REFERENCES.items():
    actual = hashlib.sha256((ROOT / relative).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {relative}")

module = (ROOT / "crates/smr-engine/src/mod_file_conflict_analysis.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
cs_harness = (ROOT / "scripts/diff-csharp-harness/Harness.cs").read_text(encoding="utf-8")
rs_harness = (ROOT / "crates/smr-engine/examples/diff_harness.rs").read_text(encoding="utf-8")
diff_script = (ROOT / "scripts/verify-diff-csharp.sh").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/047.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")

for contract in (
    "pub struct ModFileConflictSource",
    "pub struct ModFileConflictInput",
    "pub struct ModFileConflictAnalysis",
    "pub fn analyze_mod_file_conflicts(",
    "fn participating_sources(",
    "fn scoped_member_conflict(",
    "fn normalized_source_indices(",
    "enum_conflict_sources(&enum_file, None)",
    "has_precompiled_priority_conflict",
    "has_blob_loose_conflict",
    "has_wrapper_conflict",
    "display_sources",
    "xml_override_policy_suppresses_conflict",
):
    if contract not in module:
        raise SystemExit(f"FAIL: missing ModFile conflict contract: {contract}")
if len(re.findall(r"#\[test\]", module)) < 12:
    raise SystemExit("FAIL: expected at least 12 ModFile conflict regression tests")
if "pub mod mod_file_conflict_analysis;" not in lib:
    raise SystemExit("FAIL: mod_file_conflict_analysis module is not exported")
for export in (
    "analyze_mod_file_conflicts",
    "ModFileConflictAnalysis",
    "ModFileConflictInput",
    "ModFileConflictSource",
):
    if export not in lib:
        raise SystemExit(f"FAIL: lib.rs is missing {export}")
if 'case "mod-file-conflicts"' not in cs_harness or '"mod-file-conflicts" =>' not in rs_harness:
    raise SystemExit("FAIL: C#/Rust ModFile conflict differential modes are not wired")
if 'mod-file-conflicts' not in diff_script:
    raise SystemExit("FAIL: differential script does not compare ModFile conflict aggregation")
if not re.search(r"\*\*Current batch:\*\* (?:0*47|0*48|0*49|0*[5-9][0-9]|[1-9][0-9]{2})", status):
    raise SystemExit("FAIL: PORT_STATUS does not identify Batch 047")
if "ModFile.cs` | 463 | Partial in batches 045–048" not in remaining and "ModFile.cs` | 463 | Completed in batches 045–048" not in remaining:
    raise SystemExit("FAIL: remaining-port inventory does not identify the Batch 047 ModFile extension")
range_match = re.search(r"porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if "porting/batches/047.md" not in readme or not range_match or int(range_match.group(1)) < 47:
    raise SystemExit("FAIL: Batch 047 documentation index is incomplete")
if "scripts/verify-batch-047.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 047 verifier")
if "typed fingerprints" not in batch or "invalid/missing load-order retention" not in batch:
    raise SystemExit("FAIL: Batch 047 note is missing core behavior")

subprocess.run(["bash", "-n", str(ROOT / "scripts/verify-diff-csharp.sh")], check=True)
subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 047 static verification passed.")
print("Pinned C# ModFile/FileHash/precompiled/enum/scoped-member/load-order/symbol-kind references, conflict aggregation, 12 regression tests and C#/Rust differential harness are present.")
print("This does not replace cargo fmt/check/test or running scripts/verify-diff-csharp.sh with dotnet and cargo.")
