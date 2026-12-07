#!/usr/bin/env python3
"""Static contract checks for Batch 045 ModFile path helpers."""
from pathlib import Path
import hashlib
import re
import subprocess

ROOT = Path(__file__).resolve().parents[1]
REFERENCE = ROOT / "src/WitcherScriptMerger.Engine/FileIndex/ModFile.cs"
EXPECTED_REFERENCE_SHA256 = "e29343818299b886bfc9689cca618e12369c762febdc17cffd6431d52ac7a708"
if hashlib.sha256(REFERENCE.read_bytes()).hexdigest() != EXPECTED_REFERENCE_SHA256:
    raise SystemExit("FAIL: pinned C# ModFile.cs reference changed")

module = (ROOT / "crates/smr-engine/src/mod_file_paths.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
cs_harness = (ROOT / "scripts/diff-csharp-harness/Harness.cs").read_text(encoding="utf-8")
rs_harness = (ROOT / "crates/smr-engine/examples/diff_harness.rs").read_text(encoding="utf-8")
diff_script = (ROOT / "scripts/verify-diff-csharp.sh").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/045.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")

for contract in (
    "pub fn is_script(",
    "pub fn is_xml(",
    "pub fn is_bundle(",
    "pub fn is_rs_blob(",
    "pub fn is_precompiled_script_symbol(",
    "pub fn is_text_file(",
    "pub fn get_mod_name_from_path(",
    "pub const MERGED_BUNDLE_CONTENT",
    "encode_utf16().count() + 1",
    "MissingModNameSeparator",
    "PathTooShort",
    '"Enums", "Fields", "Defaults", "Types", "Functions"',
):
    if contract not in module:
        raise SystemExit(f"FAIL: missing ModFile path contract: {contract}")

if len(re.findall(r"#\[test\]", module)) < 12:
    raise SystemExit("FAIL: expected at least 12 ModFile path regression tests")
if "pub mod mod_file_paths;" not in lib:
    raise SystemExit("FAIL: mod_file_paths module is not exported")
for export in (
    "get_mod_name_from_path",
    "is_precompiled_script_symbol",
    "is_rs_blob",
    "is_text_file",
    "ModFilePathError",
    "MERGED_BUNDLE_CONTENT",
):
    if export not in lib:
        raise SystemExit(f"FAIL: lib.rs is missing {export}")
if 'case "mod-file-paths"' not in cs_harness or '"mod-file-paths" =>' not in rs_harness:
    raise SystemExit("FAIL: C#/Rust mod-file-paths differential modes are not wired")
if "ModFile path helper JSON" not in diff_script:
    raise SystemExit("FAIL: differential script does not compare ModFile path helpers")
current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
complete_count = re.search(r"Complete C# source counterparts:\*\* (\d+) of 252", status)
partial_count = re.search(r"Partial counterparts:\*\* (\d+)", status)
not_yet_count = re.search(r"Not yet ported:\*\* (\d+)", status)
ported_count = re.search(r"Ported source files:\*\* (\d+)", remaining)
remaining_partial = re.search(r"Partial source files:\*\* (\d+)", remaining)
remaining_count = re.search(r"Not-yet-ported source files:\*\* (\d+)", remaining)
if (
    not current_batch
    or int(current_batch.group(1)) < 45
    or not complete_count
    or int(complete_count.group(1)) < 70
    or not partial_count
    or int(partial_count.group(1)) < 11
    or not not_yet_count
    or int(not_yet_count.group(1)) > 171
):
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 045 or a later batch")
if (
    not ported_count
    or int(ported_count.group(1)) < 70
    or not remaining_partial
    or int(remaining_partial.group(1)) < 11
    or not remaining_count
    or int(remaining_count.group(1)) > 171
):
    raise SystemExit("FAIL: remaining-port inventory counts are inconsistent")
if "ModFile.cs` | 463 | Partial in batches 045–048" not in remaining and "ModFile.cs` | 463 | Completed in batches 045–048" not in remaining:
    raise SystemExit("FAIL: inventory does not mark ModFile.cs as partial")
if "porting/batches/045.md" not in readme or "Batch notes:" not in porting:
    raise SystemExit("FAIL: Batch 045 documentation index is incomplete")
if "Twelve unit tests" not in batch or "remains a partial counterpart" not in batch:
    raise SystemExit("FAIL: batch note is missing test coverage or partial-port scope")
if "scripts/verify-batch-045.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 045 verifier")

subprocess.run(["bash", "-n", str(ROOT / "scripts/verify-diff-csharp.sh")], check=True)
subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 045 static verification passed.")
print("Pinned ModFile.cs reference, path classifications, UTF-16 mod-name extraction, 12 tests and C#/Rust differential harness are present.")
print("This remains a partial ModFile port; batches 046–047 add category/path resolution and load-order-aware conflict aggregation. Batch 055 adds XML tooltip formatting; runtime parity and live scanner integration remain pending.")
print("This does not replace cargo fmt/check/test or running scripts/verify-diff-csharp.sh with dotnet and cargo.")
