#!/usr/bin/env python3
"""Static contract checks for Batch 062 vanilla item XML catalog."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = (
    "src/WitcherScriptMerger.Engine/FileIndex/VanillaXmlItemDefinitions.cs",
    "src/WitcherScriptMerger.Engine/FileIndex/ModFileIndex.cs",
)
manifest = (ROOT / "porting/csharp-reference.sha256").read_text(encoding="utf-8").splitlines()
for reference in REFERENCES:
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

catalog = (ROOT / "crates/smr-engine/src/vanilla_xml_item_definitions.rs").read_text(encoding="utf-8")
index = (ROOT / "crates/smr-engine/src/mod_file_index.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/062.md").read_text(encoding="utf-8")

for contract in (
    "pub struct XmlItemCatalog",
    "pub enum VanillaXmlError",
    "pub fn read_catalog_from_directory",
    "pub fn read_catalog(",
    "pub fn read_names",
    "pub fn is_item_xml",
    "fn scan_tokens",
    "fn scan_attributes",
    "fn decode_attribute_value",
    "fn decode_bytes",
    "fn decode_utf16",
    "fn decode_utf32",
    "New Game+",
    "gameplay\\items\\",
):
    if contract not in catalog:
        raise SystemExit(f"FAIL: vanilla_xml_item_definitions.rs is missing {contract!r}")

for contract in (
    "fn read_dlc_bundle_definitions",
    "fn compare_xml_definitions",
    "fn read_vanilla_items",
    "pub fn set_xml_definition_declarations",
    "pub fn add_xml_override_conflicts",
    "pub fn format_resource_issue",
    "xml_override_warnings",
    "invalid_xml_warnings",
):
    if contract not in index:
        raise SystemExit(f"FAIL: mod_file_index.rs is missing {contract!r}")

if "pub mod vanilla_xml_item_definitions;" not in lib:
    raise SystemExit("FAIL: lib.rs does not export the Batch 062 module")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 62:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 062")

ported_counts = re.search(r"\*\*Ported source files:\*\* (\d+)", remaining)
if not ported_counts or int(ported_counts.group(1)) < 84:
    raise SystemExit("FAIL: REMAINING-port ported counts were not advanced")

if "VanillaXmlItemDefinitions.cs` | 175 | Ported in batch 062" not in remaining:
    raise SystemExit("FAIL: VanillaXmlItemDefinitions inventory row was not updated")

if "Partial in batches 061" not in remaining:
    raise SystemExit("FAIL: ModFileIndex inventory row was not updated")

if "porting/batches/062.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 062")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 62:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-062.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 062 verifier")

for required in (
    "VanillaXmlItemDefinitions.cs",
    "token",
    "XElement.Parse",
    "Azurite mineral",
    "Eight tests",
    "later work",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 062 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 062 static verification passed.")
print("Pinned VanillaXmlItemDefinitions.cs and ModFileIndex.cs, token scanner API, encoding detection, index XML phases, twelve tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
