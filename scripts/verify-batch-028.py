#!/usr/bin/env python3
"""Static source-contract checks for Batch 028; not a Rust compiler substitute."""
from __future__ import annotations

import hashlib
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

inventory = (ROOT / "crates/smr-engine/src/merge_inventory.rs").read_text(encoding="utf-8")
store = (ROOT / "crates/smr-engine/src/merge_inventory_store.rs").read_text(encoding="utf-8")
engine_lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
csharp_inventory = (ROOT / "src/WitcherScriptMerger.Engine/Inventory/MergeInventory.cs").read_text(encoding="utf-8")
csharp_store = (ROOT / "src/WitcherScriptMerger.Engine/Inventory/MergeInventoryStore.cs").read_text(encoding="utf-8")
csharp_hasher = (ROOT / "src/WitcherScriptMerger.Engine/Tools/Hasher.cs").read_text(encoding="utf-8")
csharp_xxhash = (ROOT / "src/WitcherScriptMerger.Engine/Tools/xxHash.cs").read_text(encoding="utf-8")

for contract in [
    "pub enum InventoryMergeKind",
    "pub struct InventoryChangeFlags",
    "pub blob_merge_state_xml: Option<Vec<u8>>",
    "pub root_xmlns: Vec<(String, String)>",
    "extract_blob_merge_state_xml(bytes)?",
    "extract_root_xmlns(bytes)?",
    "pub fn add_merge(",
    "pub fn remove_merge(",
]:
    assert contract in inventory, f"missing inventory contract: {contract}"

for contract in [
    "pub struct MergeInventoryStore",
    "pub fn read(&self)",
    "recover_backup_if_missing",
    "pub fn save(",
    "pub fn load_and_backfill_hashes",
    "pub fn source_hash_file",
    "wrapping_mul(2_246_822_519)",
    ".rotate_left(13)",
    "wrapping_mul(2_654_435_761)",
    "hash ^= hash >> 15",
    "format!(\"{hash:X}\")",
    "pub fn to_xml(&self)",
    '"SourceFilePath"',
    "append_xml_attribute(&mut output, \"ModIoId\"",
    "ExistingInventoryUnreadable",
    "fs::rename(path, &backup)",
    "fs::rename(&temporary, path)",
    "source_hash_file(&source_path)",
]:
    assert contract in store, f"missing inventory-store/hash contract: {contract}"

for contract in [
    "pub mod merge_inventory_store;",
    "InventoryChangeFlags",
    "InventoryMergeKind",
    "MergeInventoryStore",
    "inventory_source_hash_file",
]:
    assert contract in engine_lib, f"missing engine export: {contract}"

assert "XmlSerializer" in csharp_inventory
assert "Merges_CollectionChanged" in csharp_inventory
assert "LoadAndBackfillHashes" in csharp_store
assert "File.Replace" in csharp_store
assert "Hasher.ComputeHash" in csharp_store
assert "new xxHash" in csharp_hasher
assert "private const uint Prime1 = 2654435761u" in csharp_xxhash
assert "private const uint Prime2 = 2246822519u" in csharp_xxhash
assert "private const uint Prime3 = 3266489917u" in csharp_xxhash

assert store.count("#[test]") == 12, "expected twelve Batch 028 regression tests"

status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
note = (ROOT / "porting/batches/028.md").read_text(encoding="utf-8")
_current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
assert _current_batch and int(_current_batch.group(1)) >= 28
_coverage = re.search(r"\*\*Complete C# source counterparts:\*\* (\d+) of 252", status)
assert _coverage and int(_coverage.group(1)) >= 51
assert "**Partial counterparts:** 9." in status
assert "**Not yet ported:** 192." in status
_ported = re.search(r"\*\*Ported source files:\*\* (\d+)", remaining)
assert _ported and int(_ported.group(1)) >= 51
assert "**Partial source files:** 9" in remaining
assert "**Not-yet-ported source files:** 192" in remaining
assert "Batch 028" in note

manifest = ROOT / "porting/csharp-reference.sha256"
for line in manifest.read_text(encoding="utf-8").splitlines():
    if not line.strip():
        continue
    expected, relative = line.split("  ", 1)
    path = ROOT / relative
    assert path.is_file(), f"missing pinned C# source: {relative}"
    actual = hashlib.sha256(path.read_bytes()).hexdigest()
    assert actual == expected, f"C# reference changed: {relative}"

# Lightweight delimiter validation. This intentionally does not claim to parse Rust.
def check_delimiters(source: str, label: str) -> None:
    stack = []
    state = "code"
    block_depth = 0
    pairs = {")": "(", "]": "[", "}": "{"}
    i = 0
    line = 1
    while i < len(source):
        ch = source[i]
        nxt = source[i + 1] if i + 1 < len(source) else ""
        if ch == "\n":
            line += 1
        if state == "code":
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
                # Raw Rust strings are skipped with their matching hash count.
                hashes = 0
                j = i - 1
                while j >= 0 and source[j] == "#":
                    hashes += 1
                    j -= 1
                if j >= 0 and source[j] == "r":
                    state = "raw"
                    raw_hashes = hashes
                    i += 1
                    continue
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
    ROOT / "crates/smr-engine/src/merge_inventory_store.rs",
    ROOT / "crates/smr-engine/src/lib.rs",
]:
    check_delimiters(path.read_text(encoding="utf-8"), path.name)

print("Batch 028 static verification passed: XmlSerializer-shaped inventory writing, opaque state preservation, change tracking, recoverable store persistence and C# xxHash32 source hashing are represented. Cargo compilation and C# differential tests remain outstanding.")
