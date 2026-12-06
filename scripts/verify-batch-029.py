#!/usr/bin/env python3
"""Static source-contract checks for Batch 029; not a Rust compiler substitute."""
from __future__ import annotations

import hashlib
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
rust = (ROOT / "crates/smr-engine/src/blob_merge_lifecycle.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
source_locations = (ROOT / "src/WitcherScriptMerger.Engine/Merging/MergeSourceLocations.cs").read_text(encoding="utf-8")
lifecycle = (ROOT / "src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeLifecycle.cs").read_text(encoding="utf-8")

for contract in [
    "pub struct MergeSourceLocations",
    "pub fn find(manifest: &BlobMergeManifest)",
    "pub fn path_for(",
    "pub fn validate(",
    "hash_file(&read_path)?",
    "AmbiguousSource",
    "pub enum BlobMergeChangeKind",
    "pub struct BlobMergeChange",
    "pub struct BlobRemovalScope",
    "pub fn of(changes: &[BlobMergeChange])",
    "pub fn is_same_as(",
    "pub struct BlobMergeLifecycleState",
    "pub fn find_change(",
    "pub fn find_changes(",
    "pub fn describe(",
    "pub fn recovery_message(",
    "MissingSource",
    "DisabledSource",
    "RenamedSource",
    "ChangedSource",
    "MissingOutput",
    ".smr-disabled",
    "is_renamed_output",
    "confirmed_absence",
]:
    assert contract in rust, f"missing lifecycle contract: {contract}"

for contract in [
    "pub mod blob_merge_lifecycle;",
    "pub use blob_merge_lifecycle::{",
    "BlobMergeLifecycle",
    "BlobRemovalScope",
    "MergeSourceLocations",
]:
    assert contract in lib, f"missing engine export: {contract}"

for contract in [
    "public static IReadOnlyDictionary<string, string> Find(",
    "public static string PathFor(",
    "public static void Validate(",
    "AmbiguousMergeSourceException",
    "input.Sha256",
]:
    assert contract in source_locations, f"missing C# source-location reference: {contract}"

for contract in [
    "internal static BlobMergeChange? FindChange(",
    "internal static IReadOnlyList<BlobMergeChange> FindChanges(",
    "BlobRemovalScope Of(",
    "internal bool IsSameAs(",
    "BlobMergeChangeKind.MissingSource",
    "BlobMergeChangeKind.DisabledSource",
    "BlobMergeChangeKind.RenamedSource",
    "BlobMergeChangeKind.ChangedSource",
    "BlobMergeChangeKind.MissingOutput",
    "internal static string Describe(",
    "internal static string RecoveryMessage(",
]:
    assert contract in lifecycle, f"missing C# lifecycle reference: {contract}"

assert rust.count("#[test]") == 12, "expected twelve Batch 029 regression tests"

status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
note = (ROOT / "porting/batches/029.md").read_text(encoding="utf-8")
_current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
assert _current_batch and int(_current_batch.group(1)) >= 29
_coverage = re.search(r"\*\*Complete C# source counterparts:\*\* (\d+) of 252", status)
assert _coverage and int(_coverage.group(1)) >= 53
assert "**Partial counterparts:** 9." in status
assert "**Not yet ported:** 190." in status
_ported = re.search(r"\*\*Ported source files:\*\* (\d+)", remaining)
assert _ported and int(_ported.group(1)) >= 53
assert "**Partial source files:** 9" in remaining
assert "**Not-yet-ported source files:** 190" in remaining
assert "BlobMergeLifecycle.cs" in remaining and "Ported in batch 029" in remaining
assert "MergeSourceLocations.cs" in remaining and "Ported in batch 029" in remaining
assert "Batch 029" in note

manifest = ROOT / "porting/csharp-reference.sha256"
for line in manifest.read_text(encoding="utf-8").splitlines():
    if not line.strip():
        continue
    expected, relative = line.split("  ", 1)
    path = ROOT / relative
    assert path.is_file(), f"missing pinned C# source: {relative}"
    actual = hashlib.sha256(path.read_bytes()).hexdigest()
    assert actual == expected, f"C# reference changed: {relative}"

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
    ROOT / "crates/smr-engine/src/blob_merge_lifecycle.rs",
    ROOT / "crates/smr-engine/src/lib.rs",
]:
    check_delimiters(path.read_text(encoding="utf-8"), path.name)

print("Batch 029 static verification passed: moved-source resolution, lifecycle change classification, output detection and removal scopes are represented. Cargo compilation and C# differential tests remain outstanding.")
