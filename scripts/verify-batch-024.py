#!/usr/bin/env python3
"""Static source-contract checks for Batch 024; not a Rust compiler substitute."""
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
rust = (ROOT / "crates/smr-engine/src/vanilla_baseline.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
builder = (ROOT / "crates/smr-engine/src/merge_build.rs").read_text(encoding="utf-8")
csharp = (ROOT / "src/WitcherScriptMerger.Engine/Merging/VanillaBaselineStore.cs").read_text(encoding="utf-8")

for api in [
    "pub fn within(",
    "pub fn compact_inputs(",
    "pub fn matches(",
    "pub fn cached_entry_count(",
    "fn cache_path(",
    "fn ordinal_fold(",
    "path_within_ignore_case",
    "fn read(",
    "fn save(",
    "fn discover_vanilla_scripts(",
    "MAXIMUM_CACHE_BYTES: u64 = 16 * 1024 * 1024",
    "Vanilla baseline records changed before saving.",
    "Vanilla Baselines",
    "system_text_json_entries",
    "\\u0022",
    "\\uD83D\\uDE00",
    "The cache is an optimization only.",
    "pub mod vanilla_baseline;",
    "fingerprint_entries(&entries)",
    "compact_inputs as compact_vanilla_inputs",
    "matches as matches_vanilla_baseline",
]:
    assert api in rust or api in lib, f"missing Batch 024 contract: {api}"

for contract in [
    "internal static bool Within(",
    "internal static AppliedBlobMerge Compact(",
    "private static Entry[]? Read(",
    "private static void Save(",
    "internal static bool Matches(",
    "16 * 1024 * 1024",
    "Vanilla baseline records changed before saving.",
    "Data/Vanilla Baselines/",
    "Directory.GetFiles( baseline.Root, \"*.ws\", SearchOption.AllDirectories )",
]:
    assert contract in csharp, f"C# reference contract missing: {contract}"

assert "crate::vanilla_baseline::fingerprint_entries(&entries)" in builder
assert rust.count("#[test]") == 9, "expected nine Batch 024 regression tests"
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
assert "**Current batch:**" in status
assert "Batch 024 completes the `VanillaBaselineStore` cache lifecycle" in status
assert "Ported in batch 024" in remaining

# Lightweight delimiter validation. This is structural only and does not
# replace rustc/cargo parsing, type checking or tests.
stack = []
state = "code"
block_depth = 0
pairs = {")": "(", "]": "[", "}": "{"}
i = 0
line = 1
while i < len(rust):
    ch = rust[i]
    nxt = rust[i + 1] if i + 1 < len(rust) else ""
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
            state = "string"
            i += 1
            continue
        if ch == "'":
            # Skip Rust lifetimes; quoted character literals are checked.
            if nxt and (nxt.isalpha() or nxt == "_") and (i + 2 >= len(rust) or rust[i + 2] not in "'\\"):
                i += 1
                continue
            state = "char"
            i += 1
            continue
        if ch in "([{":
            stack.append((ch, line))
        elif ch in ")]}" :
            assert stack and stack[-1][0] == pairs[ch], f"unmatched {ch} at line {line}"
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
    i += 1

assert not stack, f"unclosed delimiters: {stack[-5:]}"
assert state in ("code", "line"), f"unterminated Rust lexical state: {state}"
print("Batch 024 static verification passed: vanilla baseline path containment, bounded persistent cache, recoverable writes, input compaction and installed-file revalidation are represented.")
