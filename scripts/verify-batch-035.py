#!/usr/bin/env python3
"""Static contract checks for the Batch 035 shared script-symbol port."""
from pathlib import Path
import hashlib
import re
import sys

ROOT = Path(__file__).resolve().parents[1]

EXPECTED_HASHES = {
    "src/WitcherScriptMerger.Engine/FileIndex/ScriptSymbolKey.cs": "37cf892850121e1df40f29530cf5f96a2a63c5eaa7167a84bfc81126f6b10b5a",
    "src/WitcherScriptMerger.Engine/FileIndex/ScriptSymbolKind.cs": "b86db7154922b83afc850147810ce4ee2550e7aaa1c5f0dc1fd2e3af7c96810c",
}

for relative, expected in EXPECTED_HASHES.items():
    actual = hashlib.sha256((ROOT / relative).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: C# reference changed: {relative}")

module = (ROOT / "crates/smr-engine/src/script_symbols.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
planning = (ROOT / "crates/smr-engine/src/blob_merge_planning.rs").read_text(encoding="utf-8")
preflight = (ROOT / "crates/smr-engine/src/blob_merge_preflight.rs").read_text(encoding="utf-8")
dependency = (ROOT / "crates/smr-engine/src/blob_dependency_analysis.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/035.md").read_text(encoding="utf-8")

for contract in (
    "pub struct ScriptSymbolKeyError",
    "pub fn script_symbol_function_key",
    "pub fn script_symbol_key",
    "pub struct ScriptSymbolKind",
    "pub const ENUM_DEFINITION",
    "pub const STRUCT_DEFINITION",
    "pub const CLASS_FUNCTION",
    "pub const GLOBAL_FUNCTION",
    "pub const GLOBAL_REPLACEMENT",
    "pub const CLASS_REPLACEMENT",
    "pub const ADDED_FUNCTION",
    "pub const WRAPPED_FUNCTION",
    "pub const EXTERNAL_FUNCTION",
    "pub const FIELD_DEFINITION",
    "pub const FIELD_DEFAULT",
    "pub const ADDED_FIELD",
    "pub const fn has_priority_definition",
    "pub const fn has_function_implementation",
    'replace(\'%\', "%25")',
    'replace(\'\\\\\', "%5C")',
    'replace(\'/\', "%2F")',
):
    if contract not in module:
        raise SystemExit(f"FAIL: missing Rust contract: {contract}")

if len(re.findall(r"#\[test\]", module)) < 8:
    raise SystemExit("FAIL: expected at least eight script-symbol regression tests")
if "pub mod script_symbols;" not in lib or "ScriptSymbolKind" not in lib:
    raise SystemExit("FAIL: shared script-symbol module/type is not exported")
if "pub type BlobScriptSymbolKind = crate::script_symbols::ScriptSymbolKind;" not in dependency:
    raise SystemExit("FAIL: blob dependency analysis does not reuse shared flags")
if "script_symbol_function_key" not in planning:
    raise SystemExit("FAIL: blob merge planning does not use shared function-key generation")
if "script_symbol_key" not in preflight or "script_symbol_function_key" not in preflight:
    raise SystemExit("FAIL: symbol-output preflight does not use shared key generation")
if ".replace('%', \"%25\")" in planning or ".replace('%', \"%25\")" in preflight:
    raise SystemExit("FAIL: duplicate symbol-key escaping remains in a consumer")
current = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current or int(current.group(1)) < 35:
    raise SystemExit("FAIL: PORT_STATUS does not record Batch 037 / 62 source counterparts")
count_ported = re.search(r"Ported source files:\*\* (\d+)", remaining)
count_new = re.search(r"Not-yet-ported source files:\*\* (\d+)", remaining)
if not count_ported or not count_new or int(count_ported.group(1)) < 65 or int(count_new.group(1)) > 177:
    raise SystemExit("FAIL: remaining-port inventory counts are inconsistent")
for filename in ("ScriptSymbolKey.cs", "ScriptSymbolKind.cs"):
    if f"{filename}` |" not in remaining or "Ported in batch 035" not in remaining:
        raise SystemExit(f"FAIL: remaining-port inventory missing Batch 035 status for {filename}")
range_match = re.search(r"porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if "porting/batches/035.md" not in readme or not range_match or int(range_match.group(1)) < 35:
    raise SystemExit("FAIL: batch documentation index is incomplete")
if "Eight unit tests" not in batch:
    raise SystemExit("FAIL: batch note does not record regression-test coverage")

print("Batch 035 static verification passed.")
print("Pinned C# references, shared key/flag contracts, consumers, exports, eight tests and port records are present.")
print("This does not replace cargo fmt/check/test or C# differential validation.")
