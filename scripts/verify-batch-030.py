#!/usr/bin/env python3
"""Static source-contract checks for Batch 030; not a Rust compiler substitute."""
from __future__ import annotations

import hashlib
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
rust = (ROOT / "crates/smr-engine/src/blob_merge_adoption.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
csharp = (ROOT / "src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeAdoption.cs").read_text(encoding="utf-8")

for contract in [
    "pub struct BlobMergeAdoptionContext",
    "pub struct BlobMergeAdoption",
    "pub fn none()",
    "pub fn prepare(",
    "pub fn output_plan(",
    "pub fn for_file(",
    "pub fn replaceable_outputs(",
    "InventoryMergeKind::Script",
    "merge.is_blob_merge()",
    "MergeInventorySnapshot::read",
    "MissingOwnedMerge",
    "AmbiguousOwnedMerge",
    "hash_file(&physical)",
    "MergeInputFile::new",
    "validate_relative_source_path",
    "Script source path escapes its managed root.",
    "item_key(item)",
    "retained_adoptions",
    "insert_ignore_ascii_case",
]:
    assert contract in rust, f"missing Rust adoption contract: {contract}"

assert "pub mod blob_merge_adoption;" in lib, "missing module export"
assert "pub use blob_merge_adoption::{" in lib, "missing adoption API re-export"

for contract in [
    "internal static BlobMergeAdoption Prepare(",
    "MergeInventory.Deserialize",
    "MergeBuilder.SafePath",
    "MergeBuilder.Hash",
    "internal MergePlan OutputPlan(",
    "internal IReadOnlyList<Merge> ForFile(",
    "internal IReadOnlyDictionary<string, string> ReplaceableOutputs(",
    "MergePlanner.Key",
    "RetainedAdoptions",
]:
    assert contract in csharp, f"missing C# reference contract: {contract}"

assert rust.count("#[test]") == 13, "expected thirteen Batch 030 regression tests"

status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
note = (ROOT / "porting/batches/030.md").read_text(encoding="utf-8")
_current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
assert _current_batch and int(_current_batch.group(1)) >= 30
_coverage = re.search(r"\*\*Complete C# source counterparts:\*\* (\d+) of 252", status)
assert _coverage and int(_coverage.group(1)) >= 54
assert "**Partial counterparts:** 9." in status
assert "**Not yet ported:** 189." in status
_ported = re.search(r"\*\*Ported source files:\*\* (\d+)", remaining)
assert _ported and int(_ported.group(1)) >= 54
assert "**Partial source files:** 9" in remaining
assert "**Not-yet-ported source files:** 189" in remaining
assert "BlobMergeAdoption.cs" in remaining and "Ported in batch 030" in remaining
assert "BlobMergeAdoption.cs" in note and "thirteen tests" in note.lower()

manifest = ROOT / "porting/csharp-reference.sha256"
for line in manifest.read_text(encoding="utf-8").splitlines():
    if not line.strip():
        continue
    expected, relative = line.split("  ", 1)
    path = ROOT / relative
    assert path.is_file(), f"missing pinned C# source: {relative}"
    actual = hashlib.sha256(path.read_bytes()).hexdigest()
    assert actual == expected, f"C# reference changed: {relative}"

# Lightweight delimiter validation catches accidental truncation without
# pretending to replace rustfmt/cargo parsing.
source = rust
pairs = {")": "(", "]": "[", "}": "{"}
stack: list[str] = []
state = "code"
i = 0
while i < len(source):
    ch = source[i]
    nxt = source[i + 1] if i + 1 < len(source) else ""
    if state == "code":
        if ch == "/" and nxt == "/":
            state = "line"
            i += 2
            continue
        if ch == "/" and nxt == "*":
            state = "block"
            i += 2
            continue
        if ch == '"':
            state = "string"
        elif ch in "([{":
            stack.append(ch)
        elif ch in ")]}":
            assert stack and stack.pop() == pairs[ch], f"unmatched {ch} in Rust source"
    elif state == "line":
        if ch == "\n":
            state = "code"
    elif state == "block":
        if ch == "*" and nxt == "/":
            state = "code"
            i += 2
            continue
    elif state == "string":
        if ch == "\\":
            i += 2
            continue
        if ch == '"':
            state = "code"
    i += 1
assert not stack, f"unclosed Rust delimiters: {stack}"
assert state in ("code", "line"), f"unterminated Rust lexical state: {state}"

print("Batch 030 static verification passed: inventory-backed ordinary-merge adoption, guarded outputs and owner restoration are represented. Cargo compilation and C# differential tests remain outstanding.")
