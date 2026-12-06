#!/usr/bin/env python3
"""Static contract checks for the Batch 039 compiled-blob symbol reader."""
from pathlib import Path
import hashlib
import re
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
REFERENCE = ROOT / "src/WitcherScriptMerger.Engine/FileIndex/RsBlobSymbolReader.cs"
EXPECTED_REFERENCE_SHA256 = "743289e7e15ef832294de4796252fb2139e34bfd2773aaa87cffbcffc3b93c77"
actual_hash = hashlib.sha256(REFERENCE.read_bytes()).hexdigest()
if actual_hash != EXPECTED_REFERENCE_SHA256:
    raise SystemExit("FAIL: pinned C# RsBlobSymbolReader.cs reference changed")

module = (ROOT / "crates/smr-engine/src/rsblob_symbol_reader.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
cache = (ROOT / "crates/smr-engine/src/script_symbol_cache.rs").read_text(encoding="utf-8")
cs_harness = (ROOT / "scripts/diff-csharp-harness/Harness.cs").read_text(encoding="utf-8")
rs_harness = (ROOT / "crates/smr-engine/examples/diff_harness.rs").read_text(encoding="utf-8")
diff_script = (ROOT / "scripts/verify-diff-csharp.sh").read_text(encoding="utf-8")
fixture_generator = ROOT / "scripts/diff-csharp-harness/make-symbol-fixture.py"
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/039.md").read_text(encoding="utf-8")

for contract in (
    "pub struct RsBlobSymbolReader;",
    "pub struct RsBlobSymbolIndex",
    "pub struct RsBlobSymbol",
    "pub enum RsBlobSymbolReaderError",
    "pub fn read_bytes(",
    "pub fn read_cached(",
    "fn read_string_table(",
    "fn read_compressed_i32(",
    "fn read_compressed_u32_count(",
    "String::from_utf16(&units)",
    "MAXIMUM_COLLECTION_COUNT: usize = 1_000_000",
    "MAXIMUM_STRING_BYTES: usize = 16 * 1024 * 1024",
    "MAXIMUM_DEFAULT_VALUE_DEPTH: usize = 64",
    "FUNCTION_IMPORT: u32 = 0x1",
    "FUNCTION_NATIVE: u32 = 0x200",
    "fn read_definitions(",
    "fn read_imports(",
    "fn add_symbol_requirements(",
    "fn indexed_symbols(",
    "fn dependencies(",
    "fn add_default_members(",
    "cache.get_or_create_index",
):
    if contract not in module:
        raise SystemExit(f"FAIL: missing compiled-blob reader contract: {contract}")

if len(re.findall(r"#\[test\]", module)) < 27:
    raise SystemExit("FAIL: expected at least 27 compiled-blob reader regression tests")
if "pub mod rsblob_symbol_reader;" not in lib:
    raise SystemExit("FAIL: rsblob_symbol_reader module is not exported")
for export in ("RsBlobSymbol", "RsBlobSymbolIndex", "RsBlobSymbolReader", "RsBlobSymbolReaderError"):
    if export not in lib:
        raise SystemExit(f"FAIL: lib.rs is missing {export}")
if "SCRIPT-MERGER-REMASTERED-RSBLOB-SYMBOLS-V8-SCOPED-MEMBERS" not in cache:
    raise SystemExit("FAIL: Batch 038 parser fingerprint contract is missing")
if 'case "rsblob-symbols"' not in cs_harness or '"rsblob-symbols" =>' not in rs_harness:
    raise SystemExit("FAIL: C#/Rust rsblob-symbols differential modes are not wired")
if '"$root/scripts/diff-csharp-harness/make-symbol-fixture.py"' not in diff_script:
    raise SystemExit("FAIL: differential script does not generate the compiled-blob fixture")
if "rsblob symbol/dependency JSON" not in diff_script:
    raise SystemExit("FAIL: differential script does not compare symbol/dependency output")
if not fixture_generator.exists():
    raise SystemExit("FAIL: deterministic .rsblob fixture generator is missing")

with tempfile.TemporaryDirectory(prefix="smr-batch-039-") as directory:
    fixture = Path(directory) / "symbols.rsblob"
    subprocess.run([sys.executable, str(fixture_generator), str(fixture)], check=True)
    if fixture.stat().st_size != 509:
        raise SystemExit(f"FAIL: deterministic fixture size changed ({fixture.stat().st_size} bytes)")

current = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current or int(current.group(1)) < 39:
    raise SystemExit("FAIL: PORT_STATUS does not record Batch 039 / 64 source counterparts")
count_ported = re.search(r"Ported source files:\*\* (\d+)", remaining)
count_new = re.search(r"Not-yet-ported source files:\*\* (\d+)", remaining)
if not count_ported or not count_new or int(count_ported.group(1)) < 65 or int(count_new.group(1)) > 177:
    raise SystemExit("FAIL: remaining-port inventory counts are inconsistent")
if "RsBlobSymbolReader.cs` | 559 | Ported in batch 039" not in remaining:
    raise SystemExit("FAIL: inventory does not mark RsBlobSymbolReader as ported")
range_match = re.search(r"porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if "porting/batches/039.md" not in readme or not range_match or int(range_match.group(1)) < 39:
    raise SystemExit("FAIL: Batch 039 documentation index is incomplete")
if "Twenty-seven unit tests" not in batch or "Function bytecode is skipped" not in batch:
    raise SystemExit("FAIL: batch note is missing coverage or reader behavior")

print("Batch 039 static verification passed.")
print("Pinned C# reader, version-1 parser sections, strict encodings, cache integration, 27 tests, fixture and differential harness are present.")
print("This does not replace cargo fmt/check/test or running scripts/verify-diff-csharp.sh with dotnet and cargo.")
