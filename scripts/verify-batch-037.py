#!/usr/bin/env python3
"""Static contract checks for the Batch 037 scoped-member type resolver."""
from pathlib import Path
import hashlib
import re

ROOT = Path(__file__).resolve().parents[1]

EXPECTED_HASHES = {
    "src/WitcherScriptMerger.Engine/FileIndex/ModFileIndex.ScopedMembers.cs": "2ee99c191b905d3db17d4246f34e002a7d2a7a962ee8c6905b387232d0fda460",
    "src/WitcherScriptMerger.Engine/FileIndex/BlobDependencyAnalyzer.cs": "2c8dfcf4f3c8effb7e8e3edf260e0c3a9ab074be16df0eb97e13b7be1510367f",
}

for relative, expected in EXPECTED_HASHES.items():
    actual = hashlib.sha256((ROOT / relative).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {relative}")

module = (ROOT / "crates/smr-engine/src/scoped_member_type_resolution.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/037.md").read_text(encoding="utf-8")

for contract in (
    "pub struct ScopedMemberTypeSource",
    "pub fn resolve_scoped_member_types(",
    "fn add_parent(",
    "source.member.key()",
    "source.member.is_default",
    "source.member.type_name",
    "source.metadata.type_parents",
    "source.source_name.to_uppercase()",
    "member.owner",
    "member.name",
    "HashSet::<String>::new()",
):
    if contract not in module:
        raise SystemExit(f"FAIL: missing Rust resolver contract: {contract}")

if len(re.findall(r"#\[test\]", module)) < 13:
    raise SystemExit("FAIL: expected at least thirteen scoped-member type-resolution tests")
if "pub mod scoped_member_type_resolution;" not in lib:
    raise SystemExit("FAIL: scoped_member_type_resolution module is not exported")
for export in ("resolve_scoped_member_types", "ScopedMemberTypeSource"):
    if export not in lib:
        raise SystemExit(f"FAIL: lib.rs is missing {export}")
if "pub mod scoped_script_member;" not in lib or "ScopedScriptMember" not in module:
    raise SystemExit("FAIL: type resolver does not reuse the Batch 036 member contract")
current = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current or int(current.group(1)) < 37:
    raise SystemExit("FAIL: PORT_STATUS does not record Batch 037 / 62 source counterparts")
count_ported = re.search(r"Ported source files:\*\* (\d+)", remaining)
count_new = re.search(r"Not-yet-ported source files:\*\* (\d+)", remaining)
if not count_ported or not count_new or int(count_ported.group(1)) < 65 or int(count_new.group(1)) > 177:
    raise SystemExit("FAIL: remaining-port inventory counts are inconsistent")
if "ModFileIndex.ScopedMembers.cs` | 66 | Ported in batch 037" not in remaining:
    raise SystemExit("FAIL: remaining-port inventory does not mark the resolver as ported")
range_match = re.search(r"porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if "porting/batches/037.md" not in readme or not range_match or int(range_match.group(1)) < 37:
    raise SystemExit("FAIL: Batch 037 documentation index is incomplete")
if "Thirteen unit tests" not in batch or "conflicting parent" not in batch:
    raise SystemExit("FAIL: batch note is missing test or ambiguity details")

print("Batch 037 static verification passed.")
print("Pinned C# sources, resolver precedence, inherited-parent handling, exports, 13 tests and port records are present.")
print("This does not replace cargo fmt/check/test or C# differential validation.")
