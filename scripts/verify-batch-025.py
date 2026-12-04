#!/usr/bin/env python3
"""Static source-contract checks for Batch 025; not a Rust compiler substitute."""
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]
persistence = (ROOT / "crates/smr-engine/src/merge_plan_persistence.rs").read_text(encoding="utf-8")
cache = (ROOT / "crates/smr-engine/src/merge_plan_cache.rs").read_text(encoding="utf-8")
plan = (ROOT / "crates/smr-engine/src/merge_plan.rs").read_text(encoding="utf-8")
blob = (ROOT / "crates/smr-engine/src/blob_merging.rs").read_text(encoding="utf-8")
engine_lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
ast = (ROOT / "crates/wscompiler-core/src/ast.rs").read_text(encoding="utf-8")
script_blob = (ROOT / "crates/wscompiler-core/src/script_blob.rs").read_text(encoding="utf-8")
core_manifest = (ROOT / "crates/wscompiler-core/Cargo.toml").read_text(encoding="utf-8")
lock = (ROOT / "Cargo.lock").read_text(encoding="utf-8")
csharp = (ROOT / "src/WitcherScriptMerger.Engine/BlobMerging/BlobMergePlanCache.cs").read_text(encoding="utf-8")
check_cache_csharp = (ROOT / "src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeCheckCache.cs").read_text(encoding="utf-8")

for contract in [
    "pub struct SavedPlanSource",
    "pub struct SavedPlanScope",
    "pub struct SavedExecutionPlan",
    "pub struct PlanCacheValidationContext",
    "pub struct CurrentPlanSource",
    "pub struct ChangedSourceFacts",
    "pub struct PersistentExecutionPlanCache",
    "pub fn matches(",
    "pub fn verify_saved_inputs(",
    "pub fn cached_plan(",
    "pub fn read(",
    "pub fn write(",
    "pub fn prune(",
    "MAXIMUM_SAVED_PLAN_BYTES: usize = 128 * 1024 * 1024",
    "MAXIMUM_SAVED_PLAN_FILES: usize = 64",
    "MAXIMUM_SAVED_PLAN_DISK_BYTES: u64 = 32 * 1024 * 1024",
    "GzDecoder",
    "GzEncoder",
    "Sha256::digest(&payload)",
    "same_input_snapshot",
    "unique_case_insensitive_keys",
    "inventory_fingerprint",
    "settings_fingerprint",
    "placement_context",
    "safe_path(current.mods_directory, relative)",
    "changed_facts.as_ref()",
    "intersects_ordinal",
    "intersects_case_insensitive",
    "source.is_mod_io && !source.state_known",
]:
    assert contract in persistence, f"missing saved-plan persistence contract: {contract}"

for contract in [
    "Serialize, Deserialize",
    "pub struct MergePlan",
    "pub struct PlannedFile",
    "pub struct MergeConflict",
]:
    assert contract in plan, f"missing serializable plan contract: {contract}"

for type_name in [
    "TypeRef", "Visibility", "AnnotationKind", "Annotation", "FieldSpecifiers",
    "FieldDecl", "FunctionSpecifiers", "Param", "FunctionDecl", "DefaultAssignment",
    "ClassDecl", "EnumDecl", "Item", "SourceFile", "Stmt", "StmtKind", "SwitchItem",
    "Expr", "ExprKind",
]:
    assert re.search(r"#\[derive\([^]]*Serialize[^]]*Deserialize[^]]*\)\]\s*pub (?:struct|enum) " + type_name + r"\b", ast), f"AST type lacks serde support: {type_name}"

assert "serde_f32" in ast and 'serialize_str("NaN")' in ast and 'serialize_str("Infinity")' in ast
assert "Serialize, Deserialize" in script_blob and "pub struct ScriptDefault" in script_blob
assert "pub mod merge_plan_persistence;" in engine_lib
assert "PersistentExecutionPlanCache" in engine_lib and "SavedExecutionPlan" in engine_lib
assert "MergeInputFile as BlobComparisonInputFile" in engine_lib, "distinct MergeInputFile types must be unambiguous"
assert "serde.workspace = true" in core_manifest
assert re.search(r'name = "wscompiler-core"\nversion = "0\.1\.0"\ndependencies = \[\s+"serde",\s+\]', lock)
assert persistence.count("#[test]") == 15, "expected fifteen Batch 025 regression tests"
assert "SavedExecutionPlan" in csharp and "GlobalInputs" in csharp
assert "RelevantChange" in check_cache_csharp and "ScopeFingerprint" in check_cache_csharp and "InventoryFingerprint" in check_cache_csharp

status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
assert "**Current batch:**" in status
assert "Batch 025 adds the persistent `SavedExecutionPlan` record" in status
assert "Partial in batch 026" in remaining or "Partial through batch 025" in remaining

# Lightweight Rust delimiter validation. This is structural only and does not
# replace rustc/cargo parsing, type checking or test execution.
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
        i += 1
    assert not stack, f"{label}: unclosed delimiters: {stack[-5:]}"
    assert state in ("code", "line"), f"{label}: unterminated lexical state {state}"

for path in [
    ROOT / "crates/smr-engine/src/merge_plan_persistence.rs",
    ROOT / "crates/smr-engine/src/merge_plan_cache.rs",
    ROOT / "crates/smr-engine/src/merge_plan.rs",
    ROOT / "crates/smr-engine/src/lib.rs",
    ROOT / "crates/wscompiler-core/src/ast.rs",
    ROOT / "crates/wscompiler-core/src/script_blob.rs",
]:
    check_delimiters(path.read_text(encoding="utf-8"), path.name)

print("Batch 025 static verification passed: serializable AST/plan contracts, persistent SHA-256/GZip saved-plan cache, source/scope invalidation, output safety and comparison-state restoration are represented. Cargo compilation and C# differential tests remain outstanding.")
