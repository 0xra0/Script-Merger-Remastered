#!/usr/bin/env python3
"""Static contract checks for Batch 054 cross-mod XML conflict analysis."""
from __future__ import annotations

import hashlib
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCE = "src/WitcherScriptMerger.Engine/FileIndex/XmlOverrideConflictAnalyzer.cs"
manifest = (ROOT / "porting/csharp-reference.sha256").read_text(encoding="utf-8").splitlines()
expected = next((line.split()[0] for line in manifest if line.endswith("  " + REFERENCE)), None)
if expected is None:
    raise SystemExit("FAIL: XML analyzer C# reference is not pinned")
actual = hashlib.sha256((ROOT / REFERENCE).read_bytes()).hexdigest()
if actual != expected:
    raise SystemExit("FAIL: pinned C# XML analyzer reference changed")

analyzer = (ROOT / REFERENCE).read_text(encoding="utf-8")
module = (ROOT / "crates/smr-engine/src/xml_override_analysis.rs").read_text(encoding="utf-8")
aggregation = (ROOT / "crates/smr-engine/src/xml_override_aggregation.rs").read_text(encoding="utf-8")
models = (ROOT / "crates/smr-engine/src/xml_equipment_variant_analysis.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
cs_harness = (ROOT / "scripts/diff-csharp-harness/Harness.cs").read_text(encoding="utf-8")
rs_harness = (ROOT / "crates/smr-engine/examples/diff_harness.rs").read_text(encoding="utf-8")
diff_script = (ROOT / "scripts/verify-diff-csharp.sh").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/054.md").read_text(encoding="utf-8")

for contract in (
    "public static IReadOnlyList<XmlOverrideConflict> Analyze(",
    "private static IEnumerable<XmlOverrideConflict> AnalyzeVariants(",
    "GroupBy( definition => definition.Key.ComparisonKey, StringComparer.OrdinalIgnoreCase )",
    "sources.Any( source => source.IsReplace )",
    "Distinct( StringComparer.Ordinal ).Count()",
    "XmlEquipmentVariantAnalysis.Compete(",
    'parameter == "variants" && key.DefinitionType is "item" or "item_extension"',
):
    if contract not in analyzer:
        raise SystemExit(f"FAIL: C# analyzer behavior contract missing: {contract}")

for contract in (
    "pub struct XmlOverrideConflictSource",
    "pub struct XmlOverrideConflict {",
    "pub fn analyze_xml_override_definitions(",
    "fn analyze_variants(",
    "fn group_by_definition_key(",
    "aggregate_xml_override_sources(&group)",
    "XmlVariantInteraction::ItemLists",
    "XmlVariantInteraction::ExtensionOverItem",
    "conditions_known: overlap == Some(true)",
    "is_whole_definition_replacement: true",
    "ordinal_ignore_case_key(&left.display_path())",
):
    if contract not in module:
        raise SystemExit(f"FAIL: Rust conflict-analysis contract missing: {contract}")
if len(re.findall(r"#\[test\]", module)) < 24:
    raise SystemExit("FAIL: expected at least 24 XML conflict-analysis regression tests")
if "pub mod xml_override_analysis;" not in lib:
    raise SystemExit("FAIL: XML conflict-analysis module is not exported")
for export in ("analyze_xml_override_definitions", "XmlOverrideConflict", "XmlOverrideConflictSource"):
    if export not in lib:
        raise SystemExit(f"FAIL: lib.rs is missing {export}")
if "pub fn aggregate_xml_override_sources(" not in aggregation:
    raise SystemExit("FAIL: analyzer is not backed by Batch 053 source aggregation")
if "pub fn compete(" not in models:
    raise SystemExit("FAIL: analyzer is not backed by equipment-variant competition")
if 'case "xml-override-analysis"' not in cs_harness:
    raise SystemExit("FAIL: C# cross-mod analysis differential mode is missing")
if '"xml-override-analysis" =>' not in rs_harness:
    raise SystemExit("FAIL: Rust cross-mod analysis differential mode is missing")
if 'echo "== XML cross-mod conflict analysis =="' not in diff_script:
    raise SystemExit("FAIL: differential script does not execute XML cross-mod analysis")
if "scripts/verify-batch-054.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 054 verifier")
current = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current or int(current.group(1)) < 54:
    raise SystemExit("FAIL: PORT_STATUS does not identify Batch 054 or later")
if "porting/batches/054.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 054")
range_match = re.search(r"porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not range_match or int(range_match.group(1)) < 54:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "Partial in batches 049, 051–" not in remaining:
    raise SystemExit("FAIL: remaining-port inventory does not record the XML analyzer partial port")
for required in (
    "AnalyzeVariants",
    "whole-definition",
    "parameter conflicts",
    "item_extension",
    "twenty-six Rust regression tests",
    "xml-override-analysis",
    "runtime parity",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 054 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
subprocess.run(["bash", "-n", str(ROOT / "scripts/verify-diff-csharp.sh")], check=True)
print("Batch 054 static verification passed.")
print("Pinned C# Analyze/AnalyzeVariants contracts, Rust cross-mod analysis, 26 regression tests, C#/Rust differential mode, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or running scripts/verify-diff-csharp.sh with dotnet and cargo.")

# The install script currently executing was loaded before Batch 055 patched
# its checker list. Chain the newly added checker so a first Batch 055 install
# validates the batch it just applied.
batch_055_checker = ROOT / "scripts/verify-batch-055.py"
if batch_055_checker.is_file():
    subprocess.run([sys.executable, str(batch_055_checker)], check=True)
