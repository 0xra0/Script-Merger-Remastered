#!/usr/bin/env python3
"""Static contract checks for Batch 052 XML override resource parsing."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/FileIndex/XmlOverrideConflictAnalyzer.cs": "72e14f3c9ca5cc4967e6e2fe975ee1af94b3e95adaf33f7394f1419b73ebd858",
    "src/WitcherScriptMerger.Engine/FileIndex/GameplayItemXml.cs": "6dfd5b4d2f09c7ba5d14097dcf83e510ad56bf78325fb06128db95266e82349b",
    "src/WitcherScriptMerger.Engine/Tools/GameXmlReader.cs": "12ba2a39575838c0f9b249e12987514ec993c5610fe61754b8e17efea8c2062d",
    "src/WitcherScriptMerger.Engine/FileIndex/XmlEquipmentVariantAnalysis.cs": "5fffa116ae740da588bca36a0661adf6034f03d6ef300c79370b23ab6b504fe3",
}
manifest = (ROOT / "porting/csharp-reference.sha256").read_text(encoding="utf-8").splitlines()
for relative, expected in REFERENCES.items():
    actual = hashlib.sha256((ROOT / relative).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {relative}")
    if f"{expected}  {relative}" not in manifest:
        raise SystemExit(f"FAIL: C# reference missing from manifest: {relative}")

analyzer = (ROOT / "src/WitcherScriptMerger.Engine/FileIndex/XmlOverrideConflictAnalyzer.cs").read_text(encoding="utf-8")
game_xml = (ROOT / "src/WitcherScriptMerger.Engine/Tools/GameXmlReader.cs").read_text(encoding="utf-8")
gameplay = (ROOT / "src/WitcherScriptMerger.Engine/FileIndex/GameplayItemXml.cs").read_text(encoding="utf-8")
module = (ROOT / "crates/smr-engine/src/xml_override_reader.rs").read_text(encoding="utf-8")
params = (ROOT / "crates/smr-engine/src/xml_equipment_variant_analysis.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
cs_harness = (ROOT / "scripts/diff-csharp-harness/Harness.cs").read_text(encoding="utf-8")
rs_harness = (ROOT / "crates/smr-engine/examples/diff_harness.rs").read_text(encoding="utf-8")
diff_script = (ROOT / "scripts/verify-diff-csharp.sh").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/052.md").read_text(encoding="utf-8")

for contract in (
    "public static IReadOnlyList<XmlOverrideDefinition> ReadBundle",
    "internal static IReadOnlyList<XmlOverrideDefinition> ReadResources",
    "internal static IReadOnlyList<XmlOverrideDefinition> ReadXml",
    "internal static string? GetMountedDlcName",
    "private static Dictionary<string, string> ReadParameters",
    "private static void ReadTags",
    "private static string CanonicalizeElement",
    "private static XmlEquipmentVariants? ReadEquipmentVariants",
):
    if contract not in analyzer:
        raise SystemExit(f"FAIL: C# XML reader reference method missing: {contract}")
for contract in (
    "Utf8BomDeclaration",
    "internal static XDocument Load",
    "internal static XmlReader Create",
    "RetainFirstStackable",
):
    if contract not in game_xml:
        raise SystemExit(f"FAIL: GameXmlReader reference contract missing: {contract}")
for contract in (
    "internal static string? RetainFirstStackable",
    "class StackableScan",
    'attribute == "stackable"',
):
    if contract not in gameplay:
        raise SystemExit(f"FAIL: GameplayItemXml reference contract missing: {contract}")

for contract in (
    "pub struct XmlOverrideResource",
    "pub enum XmlOverrideReadError",
    "pub struct XmlOverrideReadIssue",
    "pub struct XmlOverrideReadBatch",
    "pub fn get_mounted_dlc_name(",
    "pub fn get_xml_context(",
    "pub fn read_xml(",
    "pub fn read_resources(",
    "pub fn read_resources_strict(",
    "MAX_XML_CHARACTERS",
    "DtdProhibited",
    "UTF8-BOM",
    "stackable",
    "fn read_parameters(",
    "fn read_tags(",
    "fn canonicalize_element(",
    "fn read_equipment_variants(",
    "fn normalize_identity(",
    "fn normalize_value(",
):
    if contract not in module:
        raise SystemExit(f"FAIL: missing Rust XML reader contract: {contract}")
if len(re.findall(r"#\[test\]", module)) < 29:
    raise SystemExit("FAIL: expected at least 29 XML reader regression tests")
if "pub fn iter(&self) -> impl Iterator<Item = (&str, &str)>" not in params:
    raise SystemExit("FAIL: ordered XML parameter projection is missing")
if "pub mod xml_override_reader;" not in lib:
    raise SystemExit("FAIL: XML override reader module is not exported")
for export in (
    "read_xml_override_definitions",
    "read_xml_override_resources",
    "read_xml_override_resources_strict",
    "XmlOverrideReadBatch",
    "XmlOverrideReadError",
    "XmlOverrideReadIssue",
    "XmlOverrideResource",
):
    if export not in lib:
        raise SystemExit(f"FAIL: lib.rs is missing {export}")
if 'case "xml-override-reader"' not in cs_harness:
    raise SystemExit("FAIL: C# XML override reader differential mode is missing")
if '"xml-override-reader" =>' not in rs_harness:
    raise SystemExit("FAIL: Rust XML override reader differential mode is missing")
if 'echo "== XML override resource parsing and canonicalization =="' not in diff_script:
    raise SystemExit("FAIL: differential script does not execute XML override reader mode")
if "scripts/verify-batch-052.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 052 verifier")

current = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current or int(current.group(1)) < 52:
    raise SystemExit("FAIL: PORT_STATUS does not identify Batch 052 or later")
complete_count = re.search(r"\*\*Complete C# source counterparts:\*\* (\d+) of 252", status)
partial_count = re.search(r"\*\*Partial counterparts:\*\* (\d+)", status)
not_yet_count = re.search(r"\*\*Not yet ported:\*\* (\d+)", status)
if (not complete_count or int(complete_count.group(1)) < 73
        or not partial_count or int(partial_count.group(1)) < 16
        or not not_yet_count or int(not_yet_count.group(1)) > 163):
    raise SystemExit("FAIL: PORT_STATUS source counts are stale")
if "GameplayItemXml.cs` | 242 | Partial in batch 052" not in remaining and "GameplayItemXml.cs` | 242 | Ported in batches 052 and 092" not in remaining:
    raise SystemExit("FAIL: GameplayItemXml partial scope is not recorded")
if "GameXmlReader.cs` | 102 | Partial in batch 052" not in remaining and "GameXmlReader.cs` | 102 | Completed in batches 052 and 109" not in remaining:
    raise SystemExit("FAIL: GameXmlReader partial scope is not recorded")
if "XmlOverrideConflictAnalyzer.cs` | 1,023 | Partial in batches 049, 051–" not in remaining:
    raise SystemExit("FAIL: XML analyzer partial-port scope is not recorded")
ported_count = re.search(r"\*\*Ported source files:\*\* (\d+)", remaining)
partial_count = re.search(r"\*\*Partial source files:\*\* (\d+)", remaining)
not_yet_count = re.search(r"\*\*Not-yet-ported source files:\*\* (\d+)", remaining)
if (not ported_count or int(ported_count.group(1)) < 73
        or not partial_count or int(partial_count.group(1)) < 16
        or not not_yet_count or int(not_yet_count.group(1)) > 163):
    raise SystemExit("FAIL: remaining-port counts are stale")
if "porting/batches/052.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 052")
range_match = re.search(r"porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not range_match or int(range_match.group(1)) < 52:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
for required in (
    "ReadXml",
    "ReadResources",
    "GetMountedDlcName",
    "canonicalization",
    "UTF8-BOM",
    "repeated-`stackable`",
    "NFKC",
    "not a complete port",
    "29 rust regression tests",
    "xml-override-reader",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 052 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
subprocess.run(["bash", "-n", str(ROOT / "scripts/verify-diff-csharp.sh")], check=True)
print("Batch 052 static verification passed.")
print("Pinned C# XML reader references, strict resource parser, parameter/tag canonicalization, equipment-rule parsing, 29 Rust tests, C#/Rust differential mode, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or running scripts/verify-diff-csharp.sh with dotnet and cargo.")
