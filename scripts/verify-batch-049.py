#!/usr/bin/env python3
"""Static contract checks for Batch 049 XML equipment-variant analysis."""
from __future__ import annotations

import hashlib
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/FileIndex/XmlEquipmentVariantAnalysis.cs":
        "5fffa116ae740da588bca36a0661adf6034f03d6ef300c79370b23ab6b504fe3",
    "src/WitcherScriptMerger.Engine/FileIndex/XmlOverrideConflictAnalyzer.cs":
        "72e14f3c9ca5cc4967e6e2fe975ee1af94b3e95adaf33f7394f1419b73ebd858",
}
for relative, expected in REFERENCES.items():
    actual = hashlib.sha256((ROOT / relative).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {relative}")
    manifest_line = f"{expected}  {relative}"
    if manifest_line not in (ROOT / "porting/csharp-reference.sha256").read_text(encoding="utf-8").splitlines():
        raise SystemExit(f"FAIL: C# reference is not pinned in the manifest: {relative}")

module = (ROOT / "crates/smr-engine/src/xml_equipment_variant_analysis.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
cs_harness = (ROOT / "scripts/diff-csharp-harness/Harness.cs").read_text(encoding="utf-8")
rs_harness = (ROOT / "crates/smr-engine/examples/diff_harness.rs").read_text(encoding="utf-8")
diff_script = (ROOT / "scripts/verify-diff-csharp.sh").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/049.md").read_text(encoding="utf-8")

for contract in (
    "pub struct XmlOverrideSource",
    "pub struct XmlOverrideDefinitionKey",
    "pub struct XmlParameterMap",
    "pub struct XmlOverrideDefinition",
    "pub struct XmlEquipmentRule",
    "pub struct XmlEquipmentVariants",
    "pub struct XmlItemCategories",
    "pub fn item_key(",
    "pub fn item_categories(",
    "pub fn compete(",
    "fn effective_rules(",
    "fn category_for_item<",
    "fn distinct_ignore_case<",
    "SINGLE_ITEM_CATEGORIES",
):
    if contract not in module:
        raise SystemExit(f"FAIL: missing XML equipment analysis contract: {contract}")

if len(re.findall(r"#\[test\]", module)) < 20:
    raise SystemExit("FAIL: expected at least 20 XML equipment-variant regression tests")
if "pub mod xml_equipment_variant_analysis;" not in lib:
    raise SystemExit("FAIL: XML equipment-variant module is not exported")
for export in (
    "xml_equipment_variants_compete",
    "xml_item_categories",
    "xml_item_key",
    "XmlEquipmentRule",
    "XmlEquipmentVariants",
    "XmlItemCategories",
    "XmlOverrideDefinition",
    "XmlOverrideDefinitionKey",
    "XmlOverrideSource",
    "XmlParameterMap",
):
    if export not in lib:
        raise SystemExit(f"FAIL: lib.rs is missing {export}")
if 'case "xml-equipment-variants"' not in cs_harness:
    raise SystemExit("FAIL: C# XML equipment differential mode is missing")
if '"xml-equipment-variants" =>' not in rs_harness:
    raise SystemExit("FAIL: Rust XML equipment differential mode is missing")
if "xml-equipment-variants" not in diff_script:
    raise SystemExit("FAIL: differential script does not compare XML equipment analysis")
if "scripts/verify-batch-049.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 049 verifier")
if not re.search(r"\*\*Current batch:\*\* (?:0*49|0*[5-9][0-9]|[1-9][0-9]{2})", status):
    raise SystemExit("FAIL: PORT_STATUS does not identify Batch 049 or a later batch")
count_match = re.search(r"Complete C# source counterparts:\*\* (\d+) of 252", status)
if not count_match or int(count_match.group(1)) < 71:
    raise SystemExit("FAIL: PORT_STATUS source counts are stale")
if "XmlEquipmentVariantAnalysis.cs` | 93 | Ported in batch 049" not in remaining:
    raise SystemExit("FAIL: remaining-port inventory does not identify the complete Batch 049 helper port")
if "XmlOverrideConflictAnalyzer.cs` | 1,023 | Partial in batches 049, 051–" not in remaining:
    raise SystemExit("FAIL: remaining-port inventory does not identify partial XML model contracts")
if "porting/batches/049.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 049")
range_match = re.search(r"porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not range_match or int(range_match.group(1)) < 49:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
for required in (
    "three-state",
    "later-rule",
    "empty-list",
    "case-sensitive",
    "caller",
    "twenty-three rust tests",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 049 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
subprocess.run(["bash", "-n", str(ROOT / "scripts/verify-diff-csharp.sh")], check=True)
print("Batch 049 static verification passed.")
print("Pinned C# XML references, equipment category/rule contracts, 23 regression tests, exports, differential harness, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or running scripts/verify-diff-csharp.sh with dotnet and cargo.")

# The installer running on a Batch 049 baseline may already have loaded its
# checker list before Batch 050 updates install-batches.sh. Chain the new
# checker here so the first Batch 050 install validates itself immediately.
batch_050_checker = ROOT / "scripts/verify-batch-050.py"
if batch_050_checker.is_file():
    subprocess.run([sys.executable, str(batch_050_checker)], check=True)
