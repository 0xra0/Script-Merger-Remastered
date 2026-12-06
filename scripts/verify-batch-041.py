#!/usr/bin/env python3
"""Static contract checks for Batch 041 loose-script input selection."""
from pathlib import Path
import hashlib
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
REFERENCE = ROOT / "src/WitcherScriptMerger.Engine/FileIndex/ModFileIndex.ScriptSources.cs"
EXPECTED_REFERENCE_SHA256 = "164b617628ec38e35d48989d5a15289497fb60b9c9a59f30840ebcb9eaf694ef"
if hashlib.sha256(REFERENCE.read_bytes()).hexdigest() != EXPECTED_REFERENCE_SHA256:
    raise SystemExit("FAIL: pinned C# ModFileIndex.ScriptSources.cs reference changed")

module = (ROOT / "crates/smr-engine/src/script_source_selection.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
cs_harness = (ROOT / "scripts/diff-csharp-harness/Harness.cs").read_text(encoding="utf-8")
rs_harness = (ROOT / "crates/smr-engine/examples/diff_harness.rs").read_text(encoding="utf-8")
diff_script = (ROOT / "scripts/verify-diff-csharp.sh").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/041.md").read_text(encoding="utf-8")

for contract in (
    "pub struct LooseScriptInputs",
    "pub fn select_loose_script_inputs(",
    "pub fn is_content_precompiled_blob(",
    "fn content_precompiled_directory(",
    "fn script_content_directory(",
    "fn normalized_full_path(",
    "fn normalize_absolute_lexically(",
    "fn path_parent(",
    "precompiled.rsblob",
    "eq_ignore_ascii_case(\"content\")",
):
    if contract not in module:
        raise SystemExit(f"FAIL: missing script-source selection contract: {contract}")

if len(re.findall(r"#\[test\]", module)) < 25:
    raise SystemExit("FAIL: expected at least 25 script-source selection regression tests")
if "pub mod script_source_selection;" not in lib:
    raise SystemExit("FAIL: script_source_selection module is not exported")
for export in ("select_loose_script_inputs", "is_content_precompiled_blob", "LooseScriptInputs"):
    if export not in lib:
        raise SystemExit(f"FAIL: lib.rs is missing {export}")
if 'case "script-source-selection"' not in cs_harness or '"script-source-selection" =>' not in rs_harness:
    raise SystemExit("FAIL: C#/Rust script-source-selection differential modes are not wired")
if "loose script input selection JSON" not in diff_script or "script-selection-paths.txt" not in diff_script:
    raise SystemExit("FAIL: differential script does not compare a generated source-selection fixture")
current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
complete_count = re.search(r"Complete C# source counterparts:\*\* (\d+) of 252", status)
ported_count = re.search(r"Ported source files:\*\* (\d+)", remaining)
remaining_count = re.search(r"Not-yet-ported source files:\*\* (\d+)", remaining)
if (
    not current_batch
    or int(current_batch.group(1)) < 41
    or not complete_count
    or int(complete_count.group(1)) < 66
):
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 041 or a later batch")
if (
    not ported_count
    or int(ported_count.group(1)) < 66
    or not remaining_count
    or int(remaining_count.group(1)) > 176
):
    raise SystemExit("FAIL: remaining-port inventory counts are inconsistent")
if "ModFileIndex.ScriptSources.cs` | 67 | Ported in batch 041" not in remaining:
    raise SystemExit("FAIL: inventory does not mark ModFileIndex.ScriptSources as ported")
if "porting/batches/041.md" not in readme or "Batch notes:" not in porting:
    raise SystemExit("FAIL: Batch 041 documentation index is incomplete")
if "Twenty-five unit tests" not in batch or "nearest ancestor named `content`" not in batch:
    raise SystemExit("FAIL: batch note is missing test coverage or path-selection behavior")

subprocess.run(["bash", "-n", str(ROOT / "scripts/verify-diff-csharp.sh")], check=True)
print("Batch 041 static verification passed.")
print("Pinned C# source, script/blob classification, precompiled-content suppression, path normalization, 25 tests and C#/Rust differential harness are present.")
print("This does not replace cargo fmt/check/test or running scripts/verify-diff-csharp.sh with dotnet and cargo.")
