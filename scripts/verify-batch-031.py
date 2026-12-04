#!/usr/bin/env python3
"""Static source-contract checks for Batch 031; not a Rust compiler substitute."""
from __future__ import annotations

import hashlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
rust = (ROOT / "crates/smr-engine/src/blob_merge_preflight.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
csharp_preflight = (ROOT / "src/WitcherScriptMerger.Engine/BlobMerging/BlobMergePreflight.cs").read_text(encoding="utf-8")
csharp_symbols = (ROOT / "src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeSymbolOutputs.cs").read_text(encoding="utf-8")

for contract in [
    "pub struct PreflightSourceState",
    "pub struct BlobMergePreflightRequest",
    "pub struct PreflightInspection",
    "pub struct BlobMergePreflight",
    "pub fn invalidate(",
    "pub fn refresh(",
    "pub fn inspect(",
    "fn inspect_uncached(",
    "fn check_output_paths(",
    "fn is_registered_loose_merge_output(",
    "fn has_edited_compiled_output(",
    "fn ready_result(",
    "pub fn symbol_outputs(",
    "fn item_symbol_keys(",
    "fn default_member_keys(",
    "fn create_symbol_key(",
    "LOAD_ORDER_UNAVAILABLE",
    "SELECTION_NOT_CHECKED",
    "EDITED_COMPILED_OUTPUT",
    "source.is_blob && !source.is_mod_io",
    "safe_path(request.mods_directory",
    "A script definition contains an unnamed component.",
    "symbol_outputs: Some(symbol_outputs(request.plan)?)",
]:
    assert contract in rust, f"missing Rust preflight contract: {contract}"

assert "pub mod blob_merge_preflight;" in lib, "missing module declaration"
assert "pub use blob_merge_preflight::{" in lib, "missing preflight API re-export"
for contract in [
    "private BlobMergeReadiness? SelectionFailure(",
    "private void CheckOutputPaths(",
    "private bool IsLooseMergeOutput(",
    "private bool HasEditedCompiledOutput(",
    "private static BlobMergeReadiness ReadyResult(",
    "private bool IsConventionalBlob(",
]:
    assert contract in csharp_preflight, f"missing C# preflight reference: {contract}"
for contract in [
    "internal static Dictionary<string, string[]> Create(",
    "GroupBy( value => value.Symbol, StringComparer.OrdinalIgnoreCase )",
    "group.Key.ToUpperInvariant()",
    "ScopedScriptMember.FromClass",
    "ScriptSymbolKey.Function",
]:
    assert contract in csharp_symbols, f"missing C# symbol-output reference: {contract}"

assert rust.count("#[test]") == 15, "expected fifteen Batch 031 regression tests"
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
note = (ROOT / "porting/batches/031.md").read_text(encoding="utf-8")
assert "**Current batch:** 031" in status
assert "**Complete C# source counterparts:** 55 of 252." in status
assert "**Partial counterparts:** 10." in status
assert "**Not yet ported:** 187." in status
assert "**Ported source files:** 55" in remaining
assert "**Partial source files:** 10" in remaining
assert "**Not-yet-ported source files:** 187" in remaining
assert "BlobMergePreflight.cs" in remaining and "Partial in batch 031" in remaining
assert "BlobMergeSymbolOutputs.cs" in remaining and "Ported in batch 031" in remaining
assert "fifteen tests cover" in note.lower()

manifest = ROOT / "porting/csharp-reference.sha256"
for line in manifest.read_text(encoding="utf-8").splitlines():
    if not line.strip():
        continue
    expected, relative = line.split("  ", 1)
    path = ROOT / relative
    assert path.is_file(), f"missing pinned C# source: {relative}"
    actual = hashlib.sha256(path.read_bytes()).hexdigest()
    assert actual == expected, f"C# reference changed: {relative}"

# Lightweight delimiter check. Cargo/rustc remain the authoritative parser.
pairs = {")": "(", "]": "[", "}": "{"}
stack: list[str] = []
state = "code"
i = 0
while i < len(rust):
    ch = rust[i]
    nxt = rust[i + 1] if i + 1 < len(rust) else ""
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

print("Batch 031 static verification passed: resolved-selection preflight, safe output ownership checks and C#-compatible symbol-output keys are represented. Cargo compilation and C# differential tests remain outstanding.")
