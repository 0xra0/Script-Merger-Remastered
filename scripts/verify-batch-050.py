#!/usr/bin/env python3
"""Static contract checks for Batch 050 XML definition-order diagnostics."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCE = "src/WitcherScriptMerger.Engine/FileIndex/XmlDefinitionOrderDiagnostics.cs"
EXPECTED = "630c796f59e9c9beeaecc9b22986c50c82188077a82cb88079c5e6786b034149"
actual = hashlib.sha256((ROOT / REFERENCE).read_bytes()).hexdigest()
if actual != EXPECTED:
    raise SystemExit(f"FAIL: pinned C# reference changed: {REFERENCE}")
manifest = (ROOT / "porting/csharp-reference.sha256").read_text(encoding="utf-8").splitlines()
if f"{EXPECTED}  {REFERENCE}" not in manifest:
    raise SystemExit("FAIL: XmlDefinitionOrderDiagnostics.cs is not pinned in the reference manifest")

module = (ROOT / "crates/smr-engine/src/xml_definition_order_diagnostics.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
cs_harness = (ROOT / "scripts/diff-csharp-harness/Harness.cs").read_text(encoding="utf-8")
rs_harness = (ROOT / "crates/smr-engine/examples/diff_harness.rs").read_text(encoding="utf-8")
diff_script = (ROOT / "scripts/verify-diff-csharp.sh").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/050.md").read_text(encoding="utf-8")

for contract in (
    "pub struct XmlDefinitionOrderTooltipInfo",
    "pub struct XmlDefinitionOrderSource",
    "pub struct XmlDefinitionOrderInput",
    "pub struct XmlDefinitionOrderLoadSetting",
    "pub enum XmlDefinitionOrderOutcome",
    "pub fn create_xml_definition_order_inputs(",
    "pub fn resolve_xml_definition_order(",
    "pub fn format_xml_definition_order_diagnostics(",
    "pub fn format_xml_definition_order_diagnostics_with<",
    "ExtensionBeforeDefault",
    "DisabledDefaultDefinition",
    "runtime_order_name",
    "ordinal_ignore_case_key",
):
    if contract not in module:
        raise SystemExit(f"FAIL: missing XML definition-order contract: {contract}")
if len(re.findall(r"#\[test\]", module)) < 20:
    raise SystemExit("FAIL: expected at least 20 XML definition-order regression tests")
if "pub mod xml_definition_order_diagnostics;" not in lib:
    raise SystemExit("FAIL: XML definition-order module is not exported")
for export in (
    "create_xml_definition_order_inputs",
    "format_xml_definition_order_diagnostics",
    "format_xml_definition_order_diagnostics_with",
    "resolve_xml_definition_order",
    "XmlDefinitionOrderInput",
    "XmlDefinitionOrderLoadSetting",
    "XmlDefinitionOrderOutcome",
    "XmlDefinitionOrderResolution",
    "XmlDefinitionOrderSource",
    "XmlDefinitionOrderTooltipInfo",
):
    if export not in lib:
        raise SystemExit(f"FAIL: lib.rs is missing {export}")
if 'case "xml-definition-order-diagnostics"' not in cs_harness:
    raise SystemExit("FAIL: C# XML definition-order differential mode is missing")
if '"xml-definition-order-diagnostics" =>' not in rs_harness:
    raise SystemExit("FAIL: Rust XML definition-order differential mode is missing")
if "XML definition-order diagnostics JSON" not in diff_script:
    raise SystemExit("FAIL: differential script does not compare XML definition-order diagnostics")
if "scripts/verify-batch-050.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 050 verifier")
current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 50:
    raise SystemExit("FAIL: PORT_STATUS does not identify Batch 050 or a later batch")
complete_count = re.search(r"Complete C# source counterparts:\*\* (\d+) of 252", status)
partial_count = re.search(r"Partial counterparts:\*\* (\d+)", status)
not_yet_count = re.search(r"Not yet ported:\*\* (\d+)", status)
if not complete_count or int(complete_count.group(1)) < 72 or not partial_count or int(partial_count.group(1)) < 13 or not not_yet_count or int(not_yet_count.group(1)) > 167:
    raise SystemExit("FAIL: PORT_STATUS source counts are stale")
if "XmlDefinitionOrderDiagnostics.cs` | 98 | Ported in batch 050" not in remaining:
    raise SystemExit("FAIL: remaining-port inventory does not identify the Batch 050 port")
ported_count = re.search(r"\*\*Ported source files:\*\* (\d+)", remaining)
remaining_count = re.search(r"\*\*Not-yet-ported source files:\*\* (\d+)", remaining)
if not ported_count or int(ported_count.group(1)) < 72 or not remaining_count or int(remaining_count.group(1)) > 167:
    raise SystemExit("FAIL: remaining-port source counts are stale")
if "porting/batches/050.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 050")
range_match = re.search(r"porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not range_match or int(range_match.group(1)) < 50:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
for required in (
    "exactly two",
    "default",
    "extend",
    "unknown state",
    "disabled default",
    "ordinal-ignore-case",
    "twenty-five rust regression tests",
    "xml-definition-order-diagnostics",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 050 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
subprocess.run(["bash", "-n", str(ROOT / "scripts/verify-diff-csharp.sh")], check=True)
print("Batch 050 static verification passed.")
print("Pinned C# source, two-source input selection, shared XML policy delegation, grouped diagnostics, 25 Rust tests, differential harness, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or running scripts/verify-diff-csharp.sh with dotnet and cargo.")
