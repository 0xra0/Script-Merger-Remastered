#!/usr/bin/env python3
"""Static contract checks for Batch 053 per-mod XML declaration aggregation."""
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

analyzer = (ROOT / REFERENCE).read_text(encoding="utf-8")
module = (ROOT / "crates/smr-engine/src/xml_override_aggregation.rs").read_text(encoding="utf-8")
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
batch = (ROOT / "porting/batches/053.md").read_text(encoding="utf-8")

for contract in (
    "private static AggregatedDefinition AggregateSource(",
    "bool additiveSections = variantDefinitionType == \"item_extension\"",
    "bool knownSections = orderedSections",
    "private static bool SameXmlResource(",
    'parameters["variants"] = string.Join( "|", variantSections.Select',
    "definitions.Select( definition => definition.Source.ResourcePath )",
    "definitions.Select( definition => string.IsNullOrWhiteSpace( definition.ConflictMode )",
):
    if contract not in analyzer:
        raise SystemExit(f"FAIL: C# aggregation reference contract missing: {contract}")

for contract in (
    "pub struct AggregatedXmlOverrideDefinition",
    "pub fn aggregate_xml_override_source(",
    "pub fn aggregate_xml_override_sources(",
    "fn definitions_in_declaration_order(",
    "fn same_xml_resource(",
    "fn push_distinct_ignore_case(",
    "variant_sections.sort_by_key(|definition| definition.declaration_order)",
    "definition.conflict_mode == \"extend\"",
    "XmlEquipmentVariants { rules }",
):
    if contract not in module:
        raise SystemExit(f"FAIL: Rust aggregation contract missing: {contract}")
if len(re.findall(r"#\[test\]", module)) < 24:
    raise SystemExit("FAIL: expected at least 24 XML aggregation regression tests")
if "pub mod xml_override_aggregation;" not in lib:
    raise SystemExit("FAIL: XML aggregation module is not exported")
for export in (
    "aggregate_xml_override_source",
    "aggregate_xml_override_sources",
    "AggregatedXmlOverrideDefinition",
):
    if export not in lib:
        raise SystemExit(f"FAIL: lib.rs is missing {export}")
if "pub fn iter(&self) -> impl Iterator<Item = (&str, &str)>" not in models:
    raise SystemExit("FAIL: ordered XML parameter map iteration is missing")
if 'case "xml-override-aggregation"' not in cs_harness:
    raise SystemExit("FAIL: C# aggregation differential mode is missing")
if '"xml-override-aggregation" =>' not in rs_harness:
    raise SystemExit("FAIL: Rust aggregation differential mode is missing")
if 'echo "== XML per-mod declaration aggregation =="' not in diff_script:
    raise SystemExit("FAIL: differential script does not execute XML aggregation mode")
if "scripts/verify-batch-053.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 053 verifier")
current = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current or int(current.group(1)) < 53:
    raise SystemExit("FAIL: PORT_STATUS does not identify Batch 053 or later")
if "porting/batches/053.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 053")
range_match = re.search(r"porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not range_match or int(range_match.group(1)) < 53:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "Partial in batches 049, 051–" not in remaining:
    raise SystemExit("FAIL: remaining-port inventory does not record the XML analyzer partial port")
for required in (
    "AggregateSource",
    "later-declaration parameter overwrite",
    "item_extension",
    "replacement list",
    "twenty-four rust regression tests",
    "xml-override-aggregation",
    "cross-mod conflict row construction remains pending",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 053 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
subprocess.run(["bash", "-n", str(ROOT / "scripts/verify-diff-csharp.sh")], check=True)
print("Batch 053 static verification passed.")
print("Pinned C# AggregateSource contract, Rust per-mod aggregation, 24 regression tests, C#/Rust differential mode, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or running scripts/verify-diff-csharp.sh with dotnet and cargo.")
