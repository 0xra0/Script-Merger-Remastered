#!/usr/bin/env python3
"""Static contract checks for Batch 056 POTATO70 bundle indexing/extraction."""
from __future__ import annotations

import hashlib
import re
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = (
    "src/WitcherScriptMerger.Engine/FileIndex/PotatoBundleIndexReader.cs",
    "src/WitcherScriptMerger.Engine/Tools/RemasteredBundleFile.cs",
    "src/WitcherScriptMerger.Engine/FileIndex/XmlOverrideConflictAnalyzer.cs",
)
manifest = (ROOT / "porting/csharp-reference.sha256").read_text(encoding="utf-8").splitlines()
for reference in REFERENCES:
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

module = (ROOT / "crates/smr-engine/src/bundle_file.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
cs_harness = (ROOT / "scripts/diff-csharp-harness/Harness.cs").read_text(encoding="utf-8")
rs_harness = (ROOT / "crates/smr-engine/examples/diff_harness.rs").read_text(encoding="utf-8")
diff_script = (ROOT / "scripts/verify-diff-csharp.sh").read_text(encoding="utf-8")
fixture_script = ROOT / "scripts/diff-csharp-harness/make-bundle-fixture.py"
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/056.md").read_text(encoding="utf-8")

for contract in (
    'b"POTATO70"',
    "record_size: 304",
    "record_size: 320",
    "pub fn normalize_resource_path(",
    "pub fn read_index_from<",
    "pub fn read_index(",
    "pub fn list_paths(",
    "pub fn read_resources<",
    "pub fn extract_resource(",
    "MAXIMUM_RESOURCE_SIZE: usize = 512 * 1024 * 1024",
    "ZlibDecoder",
    "decode_lz4_block",
    "UnsupportedCodec",
    "OutputPathEscapes",
):
    if contract not in module:
        raise SystemExit(f"FAIL: Rust bundle implementation is missing {contract!r}")
if len(re.findall(r"#\[test\]", module)) < 21:
    raise SystemExit("FAIL: expected at least 21 bundle-index/extraction regression tests")
for contract in (
    "pub mod bundle_file;",
    "extract_remastered_bundle_resource",
    "list_remastered_bundle_paths",
    "read_remastered_bundle_index",
    "read_remastered_bundle_resources",
    "RemasteredBundleEntry",
    "MAXIMUM_RESOURCE_SIZE",
):
    if contract not in lib:
        raise SystemExit(f"FAIL: lib.rs is missing bundle export {contract!r}")
for contract in (
    "read_bundle as read_xml_override_bundle",
    "read_bundle_best_effort as read_xml_override_bundle_best_effort",
    "XmlOverrideBundleReadError",
):
    if contract not in lib:
        raise SystemExit(f"FAIL: lib.rs is missing XML-from-bundle export {contract!r}")
xml_reader = (ROOT / "crates/smr-engine/src/xml_override_reader.rs").read_text(encoding="utf-8")
for contract in (
    "pub fn read_bundle<",
    "pub fn read_bundle_best_effort<",
    "fn select_xml_resource_paths<",
    "bundle_resource_selection_filters_xml_and_deduplicates_case_insensitively",
):
    if contract not in xml_reader:
        raise SystemExit(f"FAIL: XML-from-bundle integration is missing {contract!r}")
if 'case "remastered-bundle"' not in cs_harness:
    raise SystemExit("FAIL: C# bundle differential mode is missing")
if '"remastered-bundle" =>' not in rs_harness:
    raise SystemExit("FAIL: Rust bundle differential mode is missing")
if "make-bundle-fixture.py" not in diff_script or 'cs_harness remastered-bundle' not in diff_script or 'rs_harness remastered-bundle' not in diff_script:
    raise SystemExit("FAIL: differential script does not build and compare bundle fixtures")
if "scripts/verify-batch-056.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 056 verifier")
current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if current_batch is None or int(current_batch.group(1)) < 56:
    raise SystemExit("FAIL: PORT_STATUS does not identify Batch 056 or a later batch")
if "PotatoBundleIndexReader.cs` | 201 | Ported in batch 056" not in remaining:
    raise SystemExit("FAIL: remaining-port inventory does not identify the index-reader port")
if "RemasteredBundleFile.cs` | 299 | Ported in batches 056 and 058" not in remaining:
    raise SystemExit("FAIL: remaining-port inventory does not identify the extraction/wrapper boundary")
if "porting/batches/056.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 056")
if "porting/batches/001.md` through `porting/batches/" not in porting:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
for required in (
    "304-byte",
    "320-byte",
    "POTATO70",
    "zlib",
    "LZ4",
    "512 MiB",
    "differential",
    "runtime parity is not claimed",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 056 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
subprocess.run(["bash", "-n", str(ROOT / "scripts/verify-diff-csharp.sh")], check=True)
subprocess.run(["python3", "-m", "py_compile", str(fixture_script)], check=True)
with tempfile.TemporaryDirectory(prefix="smr-bundle-fixture-check-") as temporary:
    subprocess.run(["python3", str(fixture_script), temporary], check=True)
    fixture_root = Path(temporary)
    for filename, record_size in (("potato304.bundle", 304), ("potato320.bundle", 320)):
        data = (fixture_root / filename).read_bytes()
        if data[:8] != b"POTATO70":
            raise SystemExit(f"FAIL: fixture has an invalid signature: {filename}")
        table_size = int.from_bytes(data[16:20], "little")
        if table_size == 0 or table_size % record_size != 0 or 32 + table_size > len(data):
            raise SystemExit(f"FAIL: fixture has an invalid {record_size}-byte record table")

print("Batch 056 static verification passed.")
print("Pinned C# bundle references, 21 Rust regression tests, 304/320-byte fixtures, extraction harness, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or running scripts/verify-diff-csharp.sh with dotnet and cargo.")
