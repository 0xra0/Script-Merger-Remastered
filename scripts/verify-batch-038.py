#!/usr/bin/env python3
"""Static contract checks for the Batch 038 persistent symbol-cache port."""
from pathlib import Path
import hashlib
import re

ROOT = Path(__file__).resolve().parents[1]

EXPECTED_HASHES = {
    "src/WitcherScriptMerger.Engine/FileIndex/ScriptSymbolCache.cs": "92ce6c6599d8fd0a8d0c52943c0e92b1b62ebb0e9bfa58681a173ef607315cdc",
    "src/WitcherScriptMerger.Engine/FileIndex/BlobDependencyAnalyzer.cs": "2c8dfcf4f3c8effb7e8e3edf260e0c3a9ab074be16df0eb97e13b7be1510367f",
    "src/WitcherScriptMerger.Engine/FileIndex/ScopedScriptMember.cs": "04261a90b449363f86488bc3db815a0f8bd7847ab41c33b7040e636c15086f62",
    "src/WitcherScriptMerger.Engine/FileIndex/ScriptSymbolKind.cs": "b86db7154922b83afc850147810ce4ee2550e7aaa1c5f0dc1fd2e3af7c96810c",
}

for relative, expected in EXPECTED_HASHES.items():
    actual = hashlib.sha256((ROOT / relative).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {relative}")

module = (ROOT / "crates/smr-engine/src/script_symbol_cache.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
flags = (ROOT / "crates/smr-engine/src/script_symbols.rs").read_text(encoding="utf-8")
member = (ROOT / "crates/smr-engine/src/scoped_script_member.rs").read_text(encoding="utf-8")
deps = (ROOT / "crates/smr-engine/src/blob_dependency_analysis.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/038.md").read_text(encoding="utf-8")
cs_harness = (ROOT / "scripts/diff-csharp-harness/Harness.cs").read_text(encoding="utf-8")
rs_harness = (ROOT / "crates/smr-engine/examples/diff_harness.rs").read_text(encoding="utf-8")
diff_script = (ROOT / "scripts/verify-diff-csharp.sh").read_text(encoding="utf-8")

for contract in (
    "pub struct RsBlobSymbolCache",
    "pub struct ScriptSemanticSymbol",
    "pub struct ScriptSymbolParseResult",
    "pub struct RsBlobSymbolCacheResult",
    "pub enum ScriptSymbolCacheError",
    "pub fn get_or_create<",
    "pub fn get_or_create_index<",
    "const CACHE_SCHEMA_VERSION: i32 = 5",
    "SCRIPT-MERGER-REMASTERED-RSBLOB-SYMBOLS-V8-SCOPED-MEMBERS",
    "-FULL",
    "-SYMBOLS",
    "fn compute_identity(",
    "fn normalize_symbols(",
    "fn normalize_dependencies(",
    "fn compute_symbols_sha256(",
    "fn compute_dependencies_sha256(",
    "fn try_write_atomically(",
    "fn escape_dotnet_json(",
    "cache_key_locks",
    "after_parse != identity",
):
    if contract not in module:
        raise SystemExit(f"FAIL: missing symbol-cache contract: {contract}")

if len(re.findall(r"#\[test\]", module)) < 20:
    raise SystemExit("FAIL: expected at least twenty symbol-cache regression tests")
if "pub mod script_symbol_cache;" not in lib:
    raise SystemExit("FAIL: script_symbol_cache module is not exported")
for export in ("RsBlobSymbolCache", "RsBlobSymbolCacheResult", "ScriptSemanticSymbol", "ScriptSymbolCacheError", "ScriptSymbolParseResult"):
    if export not in lib:
        raise SystemExit(f"FAIL: lib.rs is missing {export}")
if "#[serde(transparent)]" not in flags:
    raise SystemExit("FAIL: ScriptSymbolKind does not preserve numeric JSON encoding")
if '#[serde(rename = "Type")]' not in member:
    raise SystemExit("FAIL: scoped member cache JSON does not preserve the C# Type property")
if "impl Serialize for BlobDependencyRequirementKind" not in deps or "impl<'de> Deserialize<'de> for BlobDependencyRequirementKind" not in deps:
    raise SystemExit("FAIL: dependency requirement enum does not preserve numeric JSON encoding")
current = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current or int(current.group(1)) < 38:
    raise SystemExit("FAIL: PORT_STATUS does not record Batch 038 / 63 source counterparts")
count_ported = re.search(r"Ported source files:\*\* (\d+)", remaining)
count_new = re.search(r"Not-yet-ported source files:\*\* (\d+)", remaining)
if not count_ported or not count_new or int(count_ported.group(1)) < 65 or int(count_new.group(1)) > 177:
    raise SystemExit("FAIL: remaining-port inventory counts are inconsistent")
if "ScriptSymbolCache.cs` | 374 | Ported in batch 038" not in remaining:
    raise SystemExit("FAIL: remaining-port inventory does not mark ScriptSymbolCache as ported")
range_match = re.search(r"porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if "porting/batches/038.md" not in readme or not range_match or int(range_match.group(1)) < 38:
    raise SystemExit("FAIL: Batch 038 documentation index is incomplete")
if "symbol-cache" not in cs_harness or "symbol-cache" not in rs_harness or "symbol-cache/Rust entry read by C#" not in diff_script:
    raise SystemExit("FAIL: bidirectional C# cache differential harness is not wired")
if "Twenty unit tests" not in batch or "System.Text.Json-compatible" not in batch:
    raise SystemExit("FAIL: batch note is missing regression or serialization compatibility details")

print("Batch 038 static verification passed.")
print("Pinned C# sources, schema-5 cache contracts, normalization, JSON compatibility, exports, 20 tests and port records are present.")
print("This does not replace cargo fmt/check/test or a C# runtime differential run.")
