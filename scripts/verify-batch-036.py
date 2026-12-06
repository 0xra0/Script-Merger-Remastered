#!/usr/bin/env python3
"""Static contract checks for the Batch 036 scoped-script-member port."""
from pathlib import Path
import hashlib
import re

ROOT = Path(__file__).resolve().parents[1]

EXPECTED_HASHES = {
    "src/WitcherScriptMerger.Engine/FileIndex/ScopedScriptMember.cs": "04261a90b449363f86488bc3db815a0f8bd7847ab41c33b7040e636c15086f62",
    "src/WSCompiler.Core/ScriptTypeNames.cs": "ccc0a8be0547d5d04a5cb8b10cc221596b776c16ead70cb7ce6fee8604320fc5",
    "src/WSCompiler.Core/Standalone/DefaultValues.cs": "c8d66d866a0eae11852c2d66a6d29037eb705e9db4525c042c1cba502fe8fce3",
    "src/WSCompiler.Core/Recovery/SourceWriter.cs": "1580a480013289bc7ddbb4e7ffb9e1dae75d79052315514a4aae718f179720ff",
}

for relative, expected in EXPECTED_HASHES.items():
    actual = hashlib.sha256((ROOT / relative).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {relative}")

module = (ROOT / "crates/smr-engine/src/scoped_script_member.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/036.md").read_text(encoding="utf-8")

for contract in (
    "pub enum ScopedScriptMemberError",
    "pub struct ScopedScriptMember",
    "pub fn key(",
    "pub const fn kind(",
    "pub fn fingerprint(",
    "pub fn from_class(",
    "pub fn default_members(",
    "pub fn normalize_type(",
    "fn normalize_value(",
    "fn normalize_nodes(",
    "fn serialize_dotnet_json",
    "fn escape_dotnet_json",
    "0x1FC00F",
    "0x8000A",
    "0x100000",
    "DefaultValues::to_node",
    "write_expression(expression)",
):
    if contract not in module:
        raise SystemExit(f"FAIL: missing Rust contract: {contract}")

if len(re.findall(r"#\[test\]", module)) < 17:
    raise SystemExit("FAIL: expected at least seventeen scoped-member regression tests")
if "pub mod scoped_script_member;" not in lib:
    raise SystemExit("FAIL: scoped_script_member module is not exported")
for export in ("ScopedScriptMember", "ScopedScriptMemberError", "normalize_scoped_member_type"):
    if export not in lib:
        raise SystemExit(f"FAIL: lib.rs is missing {export}")
if "pub mod script_symbols;" not in lib or "script_symbol_key" not in module:
    raise SystemExit("FAIL: scoped members do not reuse the shared Batch 035 symbol-key contract")
current = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current or int(current.group(1)) < 36:
    raise SystemExit("FAIL: PORT_STATUS does not record Batch 037 / 62 source counterparts")
count_ported = re.search(r"Ported source files:\*\* (\d+)", remaining)
count_new = re.search(r"Not-yet-ported source files:\*\* (\d+)", remaining)
if not count_ported or not count_new or int(count_ported.group(1)) < 65 or int(count_new.group(1)) > 177:
    raise SystemExit("FAIL: remaining-port inventory counts are inconsistent")
if "ScopedScriptMember.cs` | 154 | Ported in batch 036" not in remaining:
    raise SystemExit("FAIL: remaining-port inventory does not mark ScopedScriptMember as ported")
range_match = re.search(r"porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if "porting/batches/036.md" not in readme or not range_match or int(range_match.group(1)) < 36:
    raise SystemExit("FAIL: Batch 036 documentation index is incomplete")
if "Seventeen unit tests" not in batch or "System.Text.Json" not in batch:
    raise SystemExit("FAIL: batch note is missing test or compatibility details")

print("Batch 036 static verification passed.")
print("Pinned C# references, scoped member contracts, AST/default integration, exports, 17 tests and port records are present.")
print("This does not replace cargo fmt/check/test or C# differential validation.")
