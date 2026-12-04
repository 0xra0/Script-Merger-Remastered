#!/usr/bin/env python3
"""Static source-contract checks for Batch 022; not a Rust compiler substitute."""
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
rust = (ROOT / "crates/smr-engine/src/merge_planner.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
plan = (ROOT / "crates/smr-engine/src/merge_plan.rs").read_text(encoding="utf-8")
csharp = (ROOT / "src/WitcherScriptMerger.Engine/Merging/MergePlan.cs").read_text(encoding="utf-8")
layout = (ROOT / "src/WitcherScriptMerger.Engine/Merging/RecoveredFileLayout.cs").read_text(encoding="utf-8")
enum_policy = (ROOT / "src/WitcherScriptMerger.Engine/Merging/EnumMergePolicy.cs").read_text(encoding="utf-8")

for api in [
    "pub struct MergePlanner", "pub fn create(", "fn choose(",
    "fn merge_members", "fn merge_class_defaults", "fn merge_class_hints",
    "fn validate_enum_values", "pub struct EnumRenumberingError", "MergePlannerError::EnumRenumbering", "fn implicit_enum_renumbering_returns_a_typed_error", "fn combine_recovered_files",
    "fn matches_retained_default", "fn normalize_default_node", "fn safe_file_component", "fn fold_case", "fn recursively_includes_loose_callers_until_compile_dependency_closure_stabilizes",
    "fn expands_additional_caller_files_from_a_module_already_included_for_another_path", "fn recursive_loose_caller_expansion_rejects_read_only_mod_io_consumers",
    "pub fn reference_mods(", "pub fn loose_compilation_references(",
    "fn related_loose_file_is_included_when_it_shares_an_affected_vanilla_path",
    "fn different_function_bodies_create_a_conflict_and_choices_are_applied",
    "fn loose_compilation_references_follow_declaration_dependencies_transitively",
    "fn recursively_includes_loose_callers_until_compile_dependency_closure_stabilizes",
    "fn recursive_loose_caller_expansion_rejects_read_only_mod_io_consumers",
    "fn expands_additional_caller_files_from_a_module_already_included_for_another_path",
    "fn retained_defaults_compare_typed_float_integer_boolean_and_array_values",
    "fn source_type_names_are_normalized_recursively_for_default_fingerprints",
    "fn ordinal_ignore_case_does_not_expand_sharp_s",
    "fn recovered_file_names_sanitize_utf16_code_units_like_dotnet_char",
]:
    assert api in rust, f"missing Rust merge planner API/behavior: {api}"

for contract in [
    "public static MergePlan Create(", "CreateScoped(", "MergeMembers(", "MergeValues(",
    "ReferenceMods(", "LooseCompilationReferences(", "CompiledDefinitions",
    "NeedsCompilation", "MergeConflict", "MergeChoice", "MergeWrapper",
]:
    assert contract in csharp, f"C# merge planner contract not represented: {contract}"

assert "Combine(" in layout
assert "EnumRenumberingException" in enum_policy
assert "pub mod merge_planner;" in lib
assert "pub use merge_planner::{loose_compilation_references, reference_mods, EnumRenumberingError, MergePlanner, MergePlannerError};" in lib
for item in ["MergePlan", "MergeModule", "MergeChoice", "PlannedFile"]:
    assert item in plan

for feature in [
    "RelatedLooseFile", "UnparsedLooseSource", "CompiledConsumer",
    "BinaryDefaults", "AddedEvent", "NativeBinding", "WrapperOrder",
    "external_edges", "included_mods", "file_overrides", "body_comparisons",
    "EnumResolver::read_enums", "DefaultValues::to_node", "keep_metadata",
    "Duplicate merge output path", "expanded_callers", "create_scoped(",
    "recursively_includes_loose_callers_until_compile_dependency_closure_stabilizes",
    "recursive_loose_caller_expansion_rejects_read_only_mod_io_consumers",
    "expands_additional_caller_files_from_a_module_already_included_for_another_path",
    "normalize_default_node", "type_ref_name",
]:
    assert feature in rust, f"missing merge planner behavior: {feature}"

status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
assert "Current batch:** 022" in status
assert "45 of 252" in status and "Partial counterparts:** 5" in status
assert "Ported source files:** 45" in remaining
assert "Partial source files:** 5" in remaining
assert "Not-yet-ported source files:** 202" in remaining

# Lightweight delimiter validation, ignoring Rust strings/comments. This is
# only a structural sanity check and deliberately does not claim parsing/typechecking.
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
            # Lifetimes are not character literals.
            if nxt and (nxt.isalpha() or nxt == "_") and (i + 2 >= len(rust) or rust[i + 2] not in "'\\"):
                i += 1
                continue
            state = "char"
            i += 1
            continue
        if ch in "([{":
            stack.append((ch, line))
        elif ch in ")]}" :
            assert stack and stack[-1][0] == pairs[ch], f"unbalanced {ch} at line {line}"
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
    elif state == "string":
        if ch == "\\":
            i += 2
            continue
        if ch == '"':
            state = "code"
    elif state == "char":
        if ch == "\\":
            i += 2
            continue
        if ch == "'":
            state = "code"
    i += 1
assert not stack and state == "code", f"unbalanced delimiters or unterminated token: {stack[-5:]}, {state}"

print("Batch 022 static verification passed: merge-plan construction, related loose-file selection, declaration/member conflict resolution, manual choices, wrapper ordering, typed retained-default normalization, .NET-style ordinal case handling and UTF-16 filename sanitization, recursive loose-caller expansion to a fixed point, enum protection, output layout, compile closure and reference discovery are represented. Rust compilation and differential tests remain outstanding.")
