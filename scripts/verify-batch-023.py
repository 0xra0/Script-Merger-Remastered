#!/usr/bin/env python3
"""Static source-contract checks for Batch 023; not a Rust compiler substitute."""
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
rust = (ROOT / "crates/smr-engine/src/merge_build.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
engine_manifest = (ROOT / "crates/smr-engine/Cargo.toml").read_text(encoding="utf-8")
workspace_manifest = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
lock = (ROOT / "Cargo.lock").read_text(encoding="utf-8")
builder = (ROOT / "src/WitcherScriptMerger.Engine/Merging/MergeBuilder.cs").read_text(encoding="utf-8")
defaults = (ROOT / "src/WitcherScriptMerger.Engine/Merging/MergeDefaultValidation.cs").read_text(encoding="utf-8")
baseline = (ROOT / "src/WitcherScriptMerger.Engine/Merging/VanillaBaselineStore.cs").read_text(encoding="utf-8")

for contract in [
    "pub struct MergeInputFile",
    "pub struct MergeOutputFile",
    "pub struct BlobMergeManifest",
    "struct DiagnosticJson",
    "struct DefaultNodeJson",
    "pub enum MergeBuildStage",
    "pub enum MergeBuildError",
    "pub fn build(",
    "pub fn verify_inputs(",
    "pub fn safe_path(",
    "pub fn describe_vanilla_baseline(",
    "fn verify_defaults(",
    "fn compiled_default_values(",
    "fn read_compiled_default_values(",
    "fn new_manifest_id(",
    "The previous compiled merge changed.",
    "Source changed; rescan before merging:",
    "The merged output changed or omitted the starting value of",
]:
    assert contract in rust, f"missing Rust candidate-builder contract: {contract}"

for contract in [
    "VerifyInputs( inputs )",
    "cachedCompilation",
    "Compiler.CompileSources",
    "MergeDefaultValidation.Verify",
    "ManifestSchema = 4",
    "SafePath(",
]:
    assert contract in builder, f"missing C# builder reference: {contract}"

assert "BinaryValues( type.Defaults )" in defaults
assert "CompiledValues( type )" in defaults
assert "internal static VanillaBaseline? Describe(" in baseline
assert "pub mod merge_build;" in lib
assert "build_merge_candidate" in lib
assert "serde.workspace = true" in engine_manifest
assert "serde_json.workspace = true" in engine_manifest
assert 'serde = { version = "1", features = ["derive"] }' in workspace_manifest
assert '"serde_derive"' in lock
assert rust.count("#[test]") == 8, "expected eight Batch 023 regression tests"

# Structural delimiter check; handles ordinary strings, chars and comments.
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
            # Skip lifetime tokens such as 'a / '_; treat quoted forms as chars.
            if nxt == "_" or nxt.isalpha():
                end = i + 2
                while end < len(rust) and (rust[end].isalnum() or rust[end] == "_"):
                    end += 1
                if end >= len(rust) or rust[end] != "'":
                    i = end
                    continue
            state = "char"
            i += 1
            continue
        if ch in "([{":
            stack.append((ch, line))
        elif ch in ")]}":
            assert stack and stack[-1][0] == pairs[ch], f"unmatched {ch} on line {line}"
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

assert not stack, f"unclosed delimiter: {stack[-1] if stack else None}"
assert state in ("code", "line"), f"unterminated lexical state: {state}"

print("Batch 023 static verification passed: candidate building, source/default verification, safe managed paths, input hashing, schema-4 manifest and vanilla baseline description are represented. Rust compilation and differential tests remain outstanding.")
