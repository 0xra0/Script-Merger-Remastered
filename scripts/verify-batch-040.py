#!/usr/bin/env python3
"""Static contract checks for Batch 040's loose WitcherScript reader."""
from pathlib import Path
import hashlib
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
REFERENCE = ROOT / "src/WitcherScriptMerger.Engine/FileIndex/WitcherScriptSymbolReader.cs"
EXPECTED_REFERENCE_SHA256 = "1ccf52e1b04b5c575e0ce5f48fc867d8181d0e4c2a14b6fc72493958df1fe99c"
if hashlib.sha256(REFERENCE.read_bytes()).hexdigest() != EXPECTED_REFERENCE_SHA256:
    raise SystemExit("FAIL: pinned C# WitcherScriptSymbolReader.cs reference changed")

module = (ROOT / "crates/smr-engine/src/witcher_script_symbol_reader.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
cs_harness = (ROOT / "scripts/diff-csharp-harness/Harness.cs").read_text(encoding="utf-8")
rs_harness = (ROOT / "crates/smr-engine/examples/diff_harness.rs").read_text(encoding="utf-8")
diff_script = (ROOT / "scripts/verify-diff-csharp.sh").read_text(encoding="utf-8")
fixture = ROOT / "scripts/diff-csharp-harness/fixtures/symbols.ws"
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/040.md").read_text(encoding="utf-8")

for contract in (
    "pub struct WitcherScriptSymbolReader;",
    "pub struct WitcherScriptFunctionSymbol",
    "pub struct WitcherScriptSymbolReadOptions",
    "pub struct WitcherScriptSymbolReadResult",
    "pub fn read_bytes(",
    "pub fn read_text(",
    "pub fn mark_vanilla_equivalent(",
    "pub fn have_equivalent_code(",
    "fn decode_utf16(",
    "fn collect_declared_types(",
    "fn try_read_added_field(",
    "fn try_read_class_header(",
    "fn try_read_state_header(",
    "fn try_read_member(",
    "fn try_record_function(",
    "fn create_definition_fingerprint(",
    "fn tokenize(",
    "ScopedScriptMember::from_class",
    "ScriptSymbolKind::WRAPPED_FUNCTION",
    "ScriptSymbolKind::CLASS_REPLACEMENT",
    "ScriptSymbolKind::ADDED_FUNCTION",
    "ScriptSymbolKind::GLOBAL_REPLACEMENT",
    "Unterminated block comment in merge-comparison source.",
):
    if contract not in module:
        raise SystemExit(f"FAIL: missing loose-source reader contract: {contract}")

if len(re.findall(r"#\[test\]", module)) < 28:
    raise SystemExit("FAIL: expected at least 28 WitcherScript reader regression tests")
if "pub mod witcher_script_symbol_reader;" not in lib:
    raise SystemExit("FAIL: WitcherScript symbol reader module is not exported")
for export in (
    "WitcherScriptFunctionSymbol",
    "WitcherScriptSymbolReadOptions",
    "WitcherScriptSymbolReadResult",
    "WitcherScriptSymbolReader",
    "WitcherScriptSymbolReaderError",
):
    if export not in lib:
        raise SystemExit(f"FAIL: lib.rs is missing {export}")
if 'case "witcher-symbols"' not in cs_harness or '"witcher-symbols" =>' not in rs_harness:
    raise SystemExit("FAIL: C#/Rust loose-source differential modes are not wired")
if "WitcherScript symbol/member JSON" not in diff_script:
    raise SystemExit("FAIL: differential script does not compare loose-source symbol/member JSON")
if not fixture.exists() or "@addField(Actor)" not in fixture.read_text(encoding="utf-8"):
    raise SystemExit("FAIL: loose-source differential fixture is missing annotation coverage")

subprocess.run(["bash", "-n", str(ROOT / "scripts/verify-diff-csharp.sh")], check=True)
current = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current or int(current.group(1)) < 40:
    raise SystemExit("FAIL: PORT_STATUS does not record Batch 040 / 65 source counterparts")
count_ported = re.search(r"Ported source files:\*\* (\d+)", remaining)
count_new = re.search(r"Not-yet-ported source files:\*\* (\d+)", remaining)
if not count_ported or not count_new or int(count_ported.group(1)) < 65 or int(count_new.group(1)) > 177:
    raise SystemExit("FAIL: remaining-port inventory counts are inconsistent")
if "WitcherScriptSymbolReader.cs` | 689 | Ported in batch 040" not in remaining:
    raise SystemExit("FAIL: inventory does not mark WitcherScriptSymbolReader as ported")
range_match = re.search(r"porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if "porting/batches/040.md" not in readme or not range_match or int(range_match.group(1)) < 40:
    raise SystemExit("FAIL: Batch 040 documentation index is incomplete")
if "Twenty-eight unit tests" not in batch or "vanilla-equivalence" not in batch:
    raise SystemExit("FAIL: batch note is missing test coverage or behavior")

print("Batch 040 static verification passed.")
print("Pinned C# source, tolerant token scan, AST member projection, annotations, fingerprints, vanilla comparison and differential harness are present.")
print("This does not replace cargo fmt/check/test or running scripts/verify-diff-csharp.sh with dotnet and cargo.")
