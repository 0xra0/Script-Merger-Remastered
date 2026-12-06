#!/usr/bin/env python3
"""Static contract checks for Batch 044 file-index category metadata."""
from pathlib import Path
import hashlib
import re
import subprocess

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    ROOT / "src/WitcherScriptMerger.Engine/FileIndex/ModFileCategory.cs":
        "d1d4b6f9095f98626021f336f9c4f898a209a2acab655bc3423d03cc9d711cc7",
    ROOT / "src/WitcherScriptMerger.Engine/FileIndex/Categories.cs":
        "9a3c5fe72c3b887a847d4d7a0cc4e5b1dc0362c30fd2b2bd8216b98190468268",
}
for path, expected in REFERENCES.items():
    if hashlib.sha256(path.read_bytes()).hexdigest() != expected:
        raise SystemExit(f"FAIL: pinned C# category reference changed: {path.name}")

module = (ROOT / "crates/smr-engine/src/mod_file_categories.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
cs_harness = (ROOT / "scripts/diff-csharp-harness/Harness.cs").read_text(encoding="utf-8")
rs_harness = (ROOT / "crates/smr-engine/examples/diff_harness.rs").read_text(encoding="utf-8")
diff_script = (ROOT / "scripts/verify-diff-csharp.sh").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/044.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")

for contract in (
    "pub enum CategoryId",
    "pub struct ModFileCategory",
    "pub fn category(id: CategoryId)",
    "pub fn all_categories()",
    "pub fn uses_dlc_runtime_order(category: &ModFileCategory)",
    "std::ptr::eq(category, &XML_DEFINITION_OVERRIDE)",
    "std::ptr::eq(category, &DLC_BUNDLE_RESOURCE)",
    "pub fn display_name_with(",
    "pub fn tool_tip_text_with(",
    '"Precompiled Script Symbols"',
):
    if contract not in module:
        raise SystemExit(f"FAIL: missing category metadata contract: {contract}")

if len(re.findall(r"#\[test\]", module)) < 8:
    raise SystemExit("FAIL: expected at least 8 category metadata regression tests")
if "pub mod mod_file_categories;" not in lib:
    raise SystemExit("FAIL: mod_file_categories module is not exported")
for export in (
    "all_mod_file_categories",
    "mod_file_category",
    "category_uses_dlc_runtime_order",
    "CategoryId",
    "ModFileCategory",
):
    if export not in lib:
        raise SystemExit(f"FAIL: lib.rs is missing {export}")
if 'case "category-metadata"' not in cs_harness or '"category-metadata" =>' not in rs_harness:
    raise SystemExit("FAIL: C#/Rust category-metadata differential modes are not wired")
if "file-index category metadata JSON" not in diff_script:
    raise SystemExit("FAIL: differential script does not compare category metadata")
if "EnableRsBlobSemanticAnalysis=true" not in diff_script:
    raise SystemExit("FAIL: C# reference build does not enable the semantic-analysis category branch")
current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
complete_count = re.search(r"Complete C# source counterparts:\*\* (\d+) of 252", status)
ported_count = re.search(r"Ported source files:\*\* (\d+)", remaining)
remaining_count = re.search(r"Not-yet-ported source files:\*\* (\d+)", remaining)
if (
    not current_batch
    or int(current_batch.group(1)) < 44
    or not complete_count
    or int(complete_count.group(1)) < 70
):
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 044 or a later batch")
if (
    not ported_count
    or int(ported_count.group(1)) < 70
    or not remaining_count
    or int(remaining_count.group(1)) > 172
):
    raise SystemExit("FAIL: remaining-port inventory counts are inconsistent")
if "Categories.cs` | 74 | Ported in batch 044" not in remaining:
    raise SystemExit("FAIL: inventory does not mark Categories.cs as ported")
if "ModFileCategory.cs` | 35 | Ported in batch 044" not in remaining:
    raise SystemExit("FAIL: inventory does not mark ModFileCategory.cs as ported")
if "porting/batches/044.md" not in readme or "Batch notes:" not in porting:
    raise SystemExit("FAIL: Batch 044 documentation index is incomplete")
if "Eight unit tests" not in batch or "reference identity" not in batch:
    raise SystemExit("FAIL: batch note is missing test coverage or identity semantics")
if "scripts/verify-batch-044.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 044 verifier")

subprocess.run(["bash", "-n", str(ROOT / "scripts/verify-diff-csharp.sh")], check=True)
subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 044 static verification passed.")
print("Pinned C# category sources, eight category descriptors, localization accessors, reference identity, 8 tests and C#/Rust differential harness are present.")
print("This does not replace cargo fmt/check/test or running scripts/verify-diff-csharp.sh with dotnet and cargo.")
