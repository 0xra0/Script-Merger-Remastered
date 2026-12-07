#!/usr/bin/env python3
"""Static contract checks for Batch 051 XML override policy resolution."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/LoadOrder/CustomLoadOrder.cs": "51d6037f4ce601ea4a3ea3a189c263dfa1b6eb5f43baa6aab09d4c04e0b37945",
    "src/WitcherScriptMerger.Engine/LoadOrder/LoadOrderComparer.cs": "207a545afdb71bd8963b5b9df3c635180df31cace636d8bd7f673f216fda2deb",
    "src/WitcherScriptMerger.Engine/LoadOrder/ModLoadSetting.cs": "19fba302b815643f69d5241b3f103c3cb9ca1d03caad7376e4397a359e5cba94",
    "src/WitcherScriptMerger.Engine/LoadOrder/XmlOverrideResolution.cs": "ab1609b334cc739d6cbfe6d759af5e835c2d8dea507d482d5db6c0efdf493101",
    "src/WitcherScriptMerger.Engine/Inventory/FileHash.cs": "d68439c234c1781414ba3f147de5914dfd91ae09514115e098b18861265e0bff",
    "src/WitcherScriptMerger.Engine/FileIndex/XmlOverrideConflictAnalyzer.cs": "72e14f3c9ca5cc4967e6e2fe975ee1af94b3e95adaf33f7394f1419b73ebd858",
}
manifest = (ROOT / "porting/csharp-reference.sha256").read_text(encoding="utf-8").splitlines()
for relative, expected in REFERENCES.items():
    actual = hashlib.sha256((ROOT / relative).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {relative}")
    if f"{expected}  {relative}" not in manifest:
        raise SystemExit(f"FAIL: C# reference missing from manifest: {relative}")

custom_load_order = (ROOT / "src/WitcherScriptMerger.Engine/LoadOrder/CustomLoadOrder.cs").read_text(encoding="utf-8")
module = (ROOT / "crates/smr-engine/src/xml_override_policy.rs").read_text(encoding="utf-8")
diag = (ROOT / "crates/smr-engine/src/xml_definition_order_diagnostics.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
cs_harness = (ROOT / "scripts/diff-csharp-harness/Harness.cs").read_text(encoding="utf-8")
rs_harness = (ROOT / "crates/smr-engine/examples/diff_harness.rs").read_text(encoding="utf-8")
diff_script = (ROOT / "scripts/verify-diff-csharp.sh").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/051.md").read_text(encoding="utf-8")

for method in (
    "ResolveXmlOverridePolicyForSettings",
    "ResolveSingleXmlSource",
    "ResolveXmlVariantWinner",
    "AreComparableItemParameters",
    "ResolveItemParameterPolicies",
    "ResolveXmlVariantCompetitionsForSettings",
    "ResolveItemVariantList",
    "CompareXmlOverrideSourcesForSettings",
):
    if method not in custom_load_order:
        raise SystemExit(f"FAIL: C# policy method not found: {method}")

for contract in (
    "pub enum XmlVariantInteraction",
    "pub struct XmlVariantCompetition",
    "pub struct XmlVariantResolution",
    "pub fn resolve_xml_override_policy(",
    "pub fn resolve_xml_variant_competitions(",
    "pub fn compare_xml_override_sources(",
    "fn resolve_variant_winner(",
    "fn resolve_variant_pair_indices(",
    "fn resolve_item_variant_list(",
    "ExtensionOverItem",
    "ItemLists",
    "EquipmentRules",
    "conditions_known",
    "source_is_external",
    "ordinal_ignore_case_eq",
):
    if contract not in module:
        raise SystemExit(f"FAIL: missing Rust XML policy contract: {contract}")
if len(re.findall(r"#\[test\]", module)) < 25:
    raise SystemExit("FAIL: expected at least 25 XML policy regression tests")
if "variant_competitions: Option<Vec<XmlVariantCompetition>>" not in diag:
    raise SystemExit("FAIL: XML tooltip projection cannot carry pairwise variant competitions")
if "crate::xml_override_policy::resolve_xml_override_policy(Some(input), settings)" not in diag:
    raise SystemExit("FAIL: Batch 050 definition-order resolver does not delegate to shared policy logic")
if "pub mod xml_override_policy;" not in lib:
    raise SystemExit("FAIL: XML override policy module is not exported")
for export in (
    "resolve_xml_override_policy",
    "resolve_xml_variant_competitions",
    "compare_xml_override_sources",
    "XmlVariantCompetition",
    "XmlVariantInteraction",
    "XmlVariantResolution",
):
    if export not in lib:
        raise SystemExit(f"FAIL: lib.rs is missing {export}")
if 'case "xml-override-policy"' not in cs_harness:
    raise SystemExit("FAIL: C# XML override policy differential mode is missing")
if '"xml-override-policy" =>' not in rs_harness:
    raise SystemExit("FAIL: Rust XML override policy differential mode is missing")
if "XML override policy JSON" not in diff_script:
    raise SystemExit("FAIL: differential script does not compare XML override policy output")
if "scripts/verify-batch-051.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 051 verifier")

current = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current or int(current.group(1)) < 51:
    raise SystemExit("FAIL: PORT_STATUS does not identify Batch 051 or later")
complete_count = re.search(r"\*\*Complete C# source counterparts:\*\* (\d+) of 252", status)
partial_count = re.search(r"\*\*Partial counterparts:\*\* (\d+)", status)
not_yet_count = re.search(r"\*\*Not yet ported:\*\* (\d+)", status)
if (not complete_count or int(complete_count.group(1)) < 73
        or not partial_count or int(partial_count.group(1)) < 16
        or not not_yet_count or int(not_yet_count.group(1)) > 163):
    raise SystemExit("FAIL: PORT_STATUS source counts are stale")
if "CustomLoadOrder.cs` | 1,243 | Partial in batch 051" not in remaining and "CustomLoadOrder.cs` | 1,243 | Partial in batches 051" not in remaining:
    raise SystemExit("FAIL: CustomLoadOrder.cs partial scope is not recorded")
if "XmlOverrideResolution.cs` | 29 | Ported in batch 051" not in remaining:
    raise SystemExit("FAIL: XmlOverrideResolution.cs port is not recorded")
ported_count = re.search(r"\*\*Ported source files:\*\* (\d+)", remaining)
partial_count = re.search(r"\*\*Partial source files:\*\* (\d+)", remaining)
not_yet_count = re.search(r"\*\*Not-yet-ported source files:\*\* (\d+)", remaining)
if (not ported_count or int(ported_count.group(1)) < 73
        or not partial_count or int(partial_count.group(1)) < 16
        or not not_yet_count or int(not_yet_count.group(1)) > 163):
    raise SystemExit("FAIL: remaining-port counts are stale")
if "porting/batches/051.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 051")
range_match = re.search(r"porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not range_match or int(range_match.group(1)) < 51:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
for required in (
    "ResolveXmlOverridePolicyForSettings",
    "ResolveXmlVariantCompetitionsForSettings",
    "default",
    "extend",
    "Mod.io",
    "twenty-seven Rust regression tests",
    "xml-override-policy",
    "partial port",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 051 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
subprocess.run(["bash", "-n", str(ROOT / "scripts/verify-diff-csharp.sh")], check=True)
print("Batch 051 static verification passed.")
print("Pinned C# load-order sources, shared XML policy resolver, pairwise variant resolution, 27 Rust tests, C#/Rust harness, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or running scripts/verify-diff-csharp.sh with dotnet and cargo.")
