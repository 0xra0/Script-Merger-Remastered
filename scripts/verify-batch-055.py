#!/usr/bin/env python3
"""Static contract checks for Batch 055 XML override tooltip generation."""
from __future__ import annotations

import hashlib
import re
import subprocess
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

csharp = (ROOT / REFERENCE).read_text(encoding="utf-8")
module = (ROOT / "crates/smr-engine/src/xml_override_tooltips.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
cs_harness = (ROOT / "scripts/diff-csharp-harness/Harness.cs").read_text(encoding="utf-8")
rs_harness = (ROOT / "crates/smr-engine/examples/diff_harness.rs").read_text(encoding="utf-8")
diff_script = (ROOT / "scripts/verify-diff-csharp.sh").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
previous_verifier = (ROOT / "scripts/verify-batch-054.py").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/055.md").read_text(encoding="utf-8")

for contract in (
    "internal static class XmlOverrideToolTips",
    "internal static string DescribeSource( ModFile conflict, FileHash source )",
    "internal static string DescribeConflict( ModFile conflict )",
    "internal static IEnumerable<string> DescribeVariantPriority(",
    "internal static IEnumerable<string> DescribePriority(",
    "private static string DisplayValue( string value )",
    "CustomLoadOrder.ResolveXmlVariantCompetitionsForSettings( settings, conflict )",
    "CustomLoadOrder.ResolveXmlOverridePolicyForSettings( settings, conflict )",
):
    if contract not in csharp:
        raise SystemExit(f"FAIL: C# tooltip behavior contract missing: {contract}")

for contract in (
    "pub struct XmlOverrideTooltipInfo",
    "pub struct XmlOverrideTooltipSource",
    "pub struct XmlOverrideTooltipFile",
    "pub category: CategoryId",
    "pub fn with_category(",
    "pub fn describe_xml_override_conflict(",
    "pub fn describe_xml_override_source(",
    "pub fn describe_xml_variant_priority(",
    "pub fn describe_xml_override_priority(",
    "pub fn from_conflict(",
    "resolve_xml_variant_competitions(Some(&input), settings)",
    "resolve_xml_override_policy(Some(&input), settings)",
    "The active item list or item_extension source is uncertain.",
    "This order uses internal DLC names; Priority cannot resolve it.",
    "fn display_value(",
):
    if contract not in module:
        raise SystemExit(f"FAIL: Rust tooltip contract missing: {contract}")
if len(re.findall(r"#\[test\]", module)) < 32:
    raise SystemExit("FAIL: expected at least 28 XML tooltip regression tests")
if "pub mod xml_override_tooltips;" not in lib:
    raise SystemExit("FAIL: XML tooltip module is not exported")
for export in (
    "describe_xml_override_conflict",
    "describe_xml_override_conflict_with",
    "describe_xml_override_source",
    "describe_xml_override_source_with",
    "describe_xml_variant_priority",
    "describe_xml_override_priority",
    "XmlOverrideTooltipFile",
):
    if export not in lib:
        raise SystemExit(f"FAIL: lib.rs is missing {export}")
if 'case "xml-override-tooltips"' not in cs_harness or 'RuntimeOrder = Describe(runtimeOrder)' not in cs_harness:
    raise SystemExit("FAIL: C# tooltip differential mode is missing its ordinary-XML priority fixture")
if '"xml-override-tooltips" =>' not in rs_harness or 'runtime_order: describe_xml_override_conflict(&runtime_order)' not in rs_harness:
    raise SystemExit("FAIL: Rust tooltip differential mode is missing its ordinary-XML priority fixture")
if 'echo "== XML override tooltip generation =="' not in diff_script:
    raise SystemExit("FAIL: differential script does not execute XML tooltip generation")
if "scripts/verify-batch-055.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 055 verifier")
if 'batch_055_checker = ROOT / "scripts/verify-batch-055.py"' not in previous_verifier:
    raise SystemExit("FAIL: Batch 054 verifier does not chain Batch 055 on first install")
current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if current_batch is None or int(current_batch.group(1)) < 55:
    raise SystemExit("FAIL: PORT_STATUS does not identify Batch 055 or a later batch")
if "porting/batches/055.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 055")
if "porting/batches/001.md` through `porting/batches/" not in porting:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "batches 049, 051–056" not in remaining or "XML conflict tooltip/priority explanations" not in remaining:
    raise SystemExit("FAIL: remaining-port inventory does not record Batch 055 tooltip coverage")
for required in (
    "DescribeSource",
    "DescribeConflict",
    "DescribeVariantPriority",
    "DescribePriority",
    "localization",
    "differential fixture",
    "remain unrun",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 055 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
subprocess.run(["bash", "-n", str(ROOT / "scripts/verify-diff-csharp.sh")], check=True)
print("Batch 055 static verification passed.")
print("Pinned C# tooltip contracts, Rust formatter, 32 regression tests, C#/Rust differential mode, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or running scripts/verify-diff-csharp.sh with dotnet and cargo.")
