#!/usr/bin/env python3
"""Static source-contract checks for Batch 027; not a Rust compiler substitute."""
from pathlib import Path
import re
from collections import Counter

ROOT = Path(__file__).resolve().parents[1]
module = (ROOT / "crates/smr-engine/src/merge_inventory.rs").read_text(encoding="utf-8")
engine_lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
workspace = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
engine_manifest = (ROOT / "crates/smr-engine/Cargo.toml").read_text(encoding="utf-8")
lock = (ROOT / "Cargo.lock").read_text(encoding="utf-8")
inventory_csharp = (ROOT / "src/WitcherScriptMerger.Engine/Inventory/MergeInventory.cs").read_text(encoding="utf-8")
store_csharp = (ROOT / "src/WitcherScriptMerger.Engine/Inventory/MergeInventoryStore.cs").read_text(encoding="utf-8")
absence_csharp = (ROOT / "src/WitcherScriptMerger.Engine/Inventory/PathAbsence.cs").read_text(encoding="utf-8")
unregistered_csharp = (ROOT / "src/WitcherScriptMerger.Engine/Inventory/UnregisteredMergeOutputs.cs").read_text(encoding="utf-8")

for contract in [
    "pub struct InventoryFileHash",
    "pub struct InventoryMerge",
    "pub struct MergeInventorySnapshot",
    "pub fn from_xml(",
    "pub fn read(",
    "pub fn contains_mod_reference(",
    "pub fn rename_mod_references(",
    "pub fn is_path_absence_confirmed(",
    "pub struct UnregisteredMergeOutput",
    "pub enum UnregisteredOutputError",
    "pub fn find_unregistered_merge_outputs(",
    "InventoryUnreadable",
    "safe_path(root, Path::new(&normalized))",
    "file_type.is_symlink()",
    "enumerate_files_without_links",
    "metadata.store",
    "DEFAULT_LOOSE_NAME",
    "DEFAULT_COMPILED_NAME",
    "quick_xml::escape::unescape",
]:
    assert contract in module, f"missing inventory/discovery contract: {contract}"

for contract in [
    "pub mod merge_inventory;",
    "pub use merge_inventory::{",
    "find_unregistered_merge_outputs",
    "is_path_absence_confirmed",
    "MergeInventorySnapshot",
    "UnregisteredMergeOutput",
]:
    assert contract in engine_lib, f"missing engine module/export: {contract}"

modules = re.findall(r"^pub mod ([A-Za-z_][A-Za-z0-9_]*);$", engine_lib, re.M)
duplicates = [name for name, count in Counter(modules).items() if count > 1]
assert not duplicates, f"duplicate module declarations remain: {duplicates}"
assert engine_lib.count("pub mod blob_merge_check_cache;") == 1
assert engine_lib.count("pub use blob_merge_check_cache::{") == 1

assert 'quick-xml = "0.41"' in workspace
assert "quick-xml.workspace = true" in engine_manifest
engine_lock = lock[lock.index('name = "smr-engine"'):]
engine_lock = engine_lock[:engine_lock.find("[[package]]")]
assert '"quick-xml"' in engine_lock
assert 'XmlSerializer' in inventory_csharp
assert "MergeInventory Deserialize" in inventory_csharp
assert "MergeInventory Read()" in store_csharp
assert "BackfillMissingHashes" in store_csharp
assert "IsConfirmed" in absence_csharp
assert "Find( string mods, string configuredName" in unregistered_csharp
assert "EnumerationOptions" in unregistered_csharp and "ReparsePoint" in unregistered_csharp
assert "internal static bool Remove(" in unregistered_csharp
assert module.count("#[test]") == 14, "expected fourteen Batch 027 regression tests"

status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
note = (ROOT / "porting/batches/027.md").read_text(encoding="utf-8")
_current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
assert _current_batch and int(_current_batch.group(1)) >= 27
assert "Complete C# source counterparts:** 49 of 252" in status
assert "Partial counterparts:** 9" in status
assert "Not yet ported:** 194" in status
assert "Ported source files:** 49" in remaining
assert "Partial source files:** 9" in remaining
assert "Not-yet-ported source files:** 194" in remaining
assert "Partial in batch 027" in remaining
assert "Batch 027" in note

def check_delimiters(source: str, label: str) -> None:
    stack = []
    state = "code"
    block_depth = 0
    raw_hashes = 0
    pairs = {")": "(", "]": "[", "}": "{"}
    i = 0
    line = 1
    while i < len(source):
        ch = source[i]
        nxt = source[i + 1] if i + 1 < len(source) else ""
        if ch == "\n":
            line += 1
        if state == "code":
            if ch == "r":
                match = re.match(r'r(#+)?"', source[i:])
                if match:
                    raw_hashes = len(match.group(1) or "")
                    state = "raw"
                    i += len(match.group(0))
                    continue
            if ch == "/" and nxt == "/":
                state = "line"
                i += 2
                continue
            if ch == "/" and nxt == "*":
                state = "block"
                block_depth = 1
                i += 2
                continue
            if ch == '"':
                state = "string"
                i += 1
                continue
            if ch == "'":
                if nxt and (nxt.isalpha() or nxt == "_"):
                    end = i + 2
                    while end < len(source) and (source[end].isalnum() or source[end] == "_"):
                        end += 1
                    if end >= len(source) or source[end] != "'":
                        i = end
                        continue
                state = "char"
                i += 1
                continue
            if ch in "([{":
                stack.append((ch, line))
            elif ch in ")]}":
                assert stack and stack[-1][0] == pairs[ch], f"{label}: unmatched {ch} at line {line}"
                stack.pop()
        elif state == "line":
            if ch == "\n":
                state = "code"
        elif state == "block":
            if ch == "/" and nxt == "*":
                block_depth += 1
                i += 2
                continue
            if ch == "*" and nxt == "/":
                block_depth -= 1
                i += 2
                if block_depth == 0:
                    state = "code"
                continue
        elif state in ("string", "char"):
            if ch == "\\":
                i += 2
                continue
            if (state == "string" and ch == '"') or (state == "char" and ch == "'"):
                state = "code"
        elif state == "raw":
            if ch == '"' and source[i + 1:i + 1 + raw_hashes] == "#" * raw_hashes:
                i += 1 + raw_hashes
                state = "code"
                continue
        i += 1
    assert not stack, f"{label}: unclosed delimiters: {stack[-5:]}"
    assert state in ("code", "line"), f"{label}: unterminated lexical state {state}"

for path in [
    ROOT / "crates/smr-engine/src/merge_inventory.rs",
    ROOT / "crates/smr-engine/src/lib.rs",
]:
    check_delimiters(path.read_text(encoding="utf-8"), path.name)

print("Batch 027 static verification passed: inventory XML projection, fail-closed read errors, path-absence semantics, safe unregistered-output discovery and duplicate module cleanup are represented. Cargo compilation and C# differential tests remain outstanding.")
