#!/usr/bin/env python3
"""Static contract checks for Batch 046 ModFile category/path resolution."""
from pathlib import Path
import hashlib
import re
import subprocess

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/FileIndex/ModFile.cs": "e29343818299b886bfc9689cca618e12369c762febdc17cffd6431d52ac7a708",
    "src/WitcherScriptMerger.Engine/Inventory/FileHash.cs": "d68439c234c1781414ba3f147de5914dfd91ae09514115e098b18861265e0bff",
    "src/WitcherScriptMerger.Engine/GameContent/GamePaths.cs": "686960c9c21847a09cab7c1d7acaaeec5b0a6401c6ffc5459ca204ffac476f90",
}
for relative, expected in REFERENCES.items():
    actual = hashlib.sha256((ROOT / relative).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {relative}")

module = (ROOT / "crates/smr-engine/src/mod_file_resolution.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
cs_harness = (ROOT / "scripts/diff-csharp-harness/Harness.cs").read_text(encoding="utf-8")
rs_harness = (ROOT / "crates/smr-engine/examples/diff_harness.rs").read_text(encoding="utf-8")
diff_script = (ROOT / "scripts/verify-diff-csharp.sh").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/046.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")

for contract in (
    "pub fn category_for_path(",
    "pub fn is_bundle_content(",
    "pub fn contains_mod(",
    "pub fn get_bundle_name(",
    "pub fn resolve_mod_file_path(",
    "pub fn resolve_vanilla_file_path<",
    "source_file_path",
    "source_directory",
    "MOD_SCRIPT_BASE",
    "MissingBundleName",
    "UnsupportedVanillaCategory",
    "UnsupportedModCategory",
    "invariant_ignore_case_eq",
):
    if contract not in module:
        raise SystemExit(f"FAIL: missing ModFile resolution contract: {contract}")
if len(re.findall(r"#\[test\]", module)) < 24:
    raise SystemExit("FAIL: expected at least 24 ModFile resolution regression tests")
if "pub mod mod_file_resolution;" not in lib:
    raise SystemExit("FAIL: mod_file_resolution module is not exported")
for export in (
    "mod_file_category_for_path",
    "mod_file_contains_mod",
    "mod_file_bundle_name",
    "mod_file_is_bundle_content",
    "resolve_mod_file_path",
    "resolve_vanilla_file_path",
    "ModFilePathContext",
    "ModFileResolutionError",
    "ModFileSource",
):
    if export not in lib:
        raise SystemExit(f"FAIL: lib.rs is missing {export}")
if 'case "mod-file-resolution"' not in cs_harness or '"mod-file-resolution" =>' not in rs_harness:
    raise SystemExit("FAIL: C#/Rust ModFile resolution differential modes are not wired")
if "ModFile category and path resolution JSON" not in diff_script:
    raise SystemExit("FAIL: differential script does not compare ModFile resolution")
if not re.search(r"\*\*Current batch:\*\* (?:0*46|0*4[7-9]|0*[5-9][0-9]|[1-9][0-9]{2})", status):
    raise SystemExit("FAIL: PORT_STATUS does not identify Batch 046")
partial_status = re.search(r"Partial counterparts:\*\* (\d+)", status)
not_yet_status = re.search(r"Not yet ported:\*\* (\d+)", status)
if not partial_status or int(partial_status.group(1)) < 12 or not not_yet_status or int(not_yet_status.group(1)) > 170:
    raise SystemExit("FAIL: partial-file counts changed unexpectedly")
partial_remaining = re.search(r"Partial source files:\*\* (\d+)", remaining)
not_yet_remaining = re.search(r"Not-yet-ported source files:\*\* (\d+)", remaining)
if not partial_remaining or int(partial_remaining.group(1)) < 12 or not not_yet_remaining or int(not_yet_remaining.group(1)) > 170:
    raise SystemExit("FAIL: remaining-port counts changed unexpectedly")
if "ModFile.cs` | 463 | Partial in batches 045–048" not in remaining and "ModFile.cs` | 463 | Completed in batches 045–048" not in remaining:
    raise SystemExit("FAIL: inventory does not identify the expanded ModFile partial port")
range_match = re.search(r"porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if "porting/batches/046.md" not in readme or not range_match or int(range_match.group(1)) < 46:
    raise SystemExit("FAIL: Batch 046 documentation index is incomplete")
if "Twenty-four Rust unit tests" not in batch or "conflict aggregation" not in batch:
    raise SystemExit("FAIL: batch note is missing coverage or remaining scope")
if "scripts/verify-batch-046.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 046 verifier")

subprocess.run(["bash", "-n", str(ROOT / "scripts/verify-diff-csharp.sh")], check=True)
subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 046 static verification passed.")
print("Pinned C# ModFile/FileHash/GamePaths references, category selection, source and vanilla path resolution, bundle ownership, 24 tests and C#/Rust differential harness are present.")
print("Batch 055 adds XML tooltip formatting; runtime parity and live scanner integration remain incomplete.")
print("This does not replace cargo fmt/check/test or running scripts/verify-diff-csharp.sh with dotnet and cargo.")
