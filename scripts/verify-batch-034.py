#!/usr/bin/env python3
"""Static contract checks for the Batch 034 dependency-analysis port."""
from pathlib import Path
import hashlib
import re
import sys

ROOT = Path(__file__).resolve().parents[1]

EXPECTED_HASHES = {
    "src/WitcherScriptMerger.Engine/FileIndex/BlobDependencyAnalyzer.cs": "2c8dfcf4f3c8effb7e8e3edf260e0c3a9ab074be16df0eb97e13b7be1510367f",
    "src/WitcherScriptMerger.Engine/FileIndex/ScriptSymbolKind.cs": "b86db7154922b83afc850147810ce4ee2550e7aaa1c5f0dc1fd2e3af7c96810c",
    "src/WitcherScriptMerger.Engine/LoadOrder/LoadOrderComparer.cs": "207a545afdb71bd8963b5b9df3c635180df31cace636d8bd7f673f216fda2deb",
    "src/WitcherScriptMerger.Engine/LoadOrder/ModLoadSetting.cs": "19fba302b815643f69d5241b3f103c3cb9ca1d03caad7376e4397a359e5cba94",
}

for relative, expected in EXPECTED_HASHES.items():
    actual = hashlib.sha256((ROOT / relative).read_bytes()).hexdigest()
    assert actual == expected, f"C# reference changed: {relative}"

module = (ROOT / "crates/smr-engine/src/blob_dependency_analysis.rs").read_text()
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text()
readme = (ROOT / "README-RUST.md").read_text()
status = (ROOT / "PORT_STATUS.md").read_text()
remaining = (ROOT / "REMAINING-port.md").read_text()
batch = (ROOT / "porting/batches/034.md").read_text()

required_contracts = [
    "pub struct BlobDependencyMetadata",
    "pub struct BlobDependencySource",
    "pub struct BlobDependencyIssue",
    "pub struct BlobModLoadSetting",
    "pub fn analyze_blob_dependencies",
    "pub fn format_blob_dependency_report",
    "fn compare_runtime_order",
    "fn has_known_enabled_state",
    "fn read_load_settings",
    "fn describe_symbols",
    "fn hyphen_list",
]
for item in required_contracts:
    assert item in module, f"Rust implementation missing {item}"

assert "pub mod blob_dependency_analysis;" in lib
for item in [
    "analyze_blob_dependencies",
    "format_blob_dependency_report",
    "BlobDependencyMetadata",
    "BlobDependencySource",
    "BlobDependencyIssue",
    "BlobModLoadSetting",
]:
    assert item in lib, f"lib.rs missing export {item}"

assert len(re.findall(r"#\[test\]", module)) >= 16, "Expected at least 16 regression tests"
assert "BlobDependencyAnalyzer.cs` | 271 | Ported in batch 034" in remaining
assert int(re.search(r"\*\*Current batch:\*\* (\d+)", status).group(1)) >= 34
assert int(re.search(r"(\d+) of 252", status).group(1)) >= 65
assert "Batch 034 ports `BlobDependencyAnalyzer.Analyze`" in status
assert "BlobDependencyAnalyzer.cs" in status and "have source-level Rust counterparts" in status
assert "porting/batches/034.md" in readme
assert "Batch 034" in batch
assert "Batch 033" in (ROOT / "porting/batches/033.md").read_text()

print("Batch 034 static verification passed.")
print("Pinned C# references, Rust contracts, exports, 16+ regression tests and port records are present.")
print("This does not replace cargo fmt/check/test or C# differential validation.")
