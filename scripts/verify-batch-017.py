#!/usr/bin/env python3
"""Static source/API checks for the ControlFlowComparison port."""
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
RUST = (ROOT / "crates/wscompiler-core/src/recovery/control_flow_comparison.rs").read_text(encoding="utf-8")
MODULE = (ROOT / "crates/wscompiler-core/src/recovery/mod.rs").read_text(encoding="utf-8")
LIB = (ROOT / "crates/wscompiler-core/src/lib.rs").read_text(encoding="utf-8")
CS = (ROOT / "src/WSCompiler.Core/Recovery/ControlFlowComparison.cs").read_text(encoding="utf-8")

required_rust = [
    "pub struct ComparedControlFlow", "pub struct ControlFlowComparisonError",
    "pub struct ControlFlowContext", "pub fn from_declarations(",
    "pub fn read(blob: &ScriptBlob, function: &ScriptFunction)",
    "pub fn read_with_context(", "fn expression_core(", "fn as_enum(",
    "fn property_type(", "fn map_types(", "fn resolve(",
    "fn function_reference(", "fn json_string(",
    "nonexecutable-import-payload", "statement-noop", "jump-forwarding",
    "unreachable-statements", "trailing-argument-placeholder",
    "negative-integer-constant", "short-circuit-grouping",
    "typed-enum-conditional", "typed-enum-constant", "enum-constant-conversion",
    "empty-loop", "SwitchLabel", "SwitchDefault", "JumpIfFalse", "ParamEnd",
    "ArrayFindFirstFast", "StaticArrayElement", "MapTryGet", "VirtualParentFunc",
    "System.Text.Json", "encode_utf16().count()",
]
missing = [marker for marker in required_rust if marker not in RUST]
if missing:
    raise SystemExit(f"ControlFlowComparison Rust implementation missing: {missing}")

for marker in (
    "mod control_flow_comparison;",
    "pub use control_flow_comparison::{ComparedControlFlow, ControlFlowComparison, ControlFlowComparisonError, ControlFlowContext};",
):
    if marker not in MODULE:
        raise SystemExit(f"Recovery module export missing: {marker}")
for marker in ("ComparedControlFlow", "ControlFlowComparison", "ControlFlowComparisonError", "ControlFlowContext"):
    if marker not in LIB:
        raise SystemExit(f"Crate-level control-flow export missing: {marker}")

for marker in (
    "public sealed record ComparedControlFlow", "public sealed class ControlFlowContext",
    "public static ComparedControlFlow Read(", "private int Resolve(",
    "private Expression ExpressionCore()", "private Expression AsEnum(",
    "private static (string Key, string Value) MapTypes(",
    'Changed("jump-forwarding")', 'Changed("unreachable-statements"',
):
    if marker not in CS:
        raise SystemExit(f"C# ControlFlowComparison reference marker missing: {marker}")

for test in (
    "return_graph_uses_canonical_expression_text",
    "jump_forwarding_does_not_change_the_graph",
    "conditional_graph_numbers_reachable_nodes_in_breadth_first_order",
    "typed_enum_constants_are_normalized_using_enum_metadata",
    "imported_functions_compare_by_native_identity",
    "nested_map_type_metadata_is_split_at_container_boundaries",
    "declaration_context_prefers_script_fields_and_resolves_inheritance",
    "graph_json_uses_system_text_json_escaping",
    "expression_text_length_uses_utf16_code_units",
):
    if f"fn {test}()" not in RUST:
        raise SystemExit(f"Missing ControlFlowComparison regression test: {test}")
if "todo!()" in RUST or "unimplemented!()" in RUST:
    raise SystemExit("Unexpected ControlFlowComparison placeholder found")

# Delimiter validation ignores comments, strings, character literals and lifetimes.
def check_delimiters(text: str, label: str) -> None:
    pairs = {"}": "{", ")": "(", "]": "["}
    stack = []
    i = 0
    while i < len(text):
        if text.startswith("//", i):
            end = text.find("\n", i + 2)
            i = len(text) if end < 0 else end + 1
            continue
        if text.startswith("/*", i):
            i += 2
            depth = 1
            while i < len(text) and depth:
                if text.startswith("/*", i): depth += 1; i += 2
                elif text.startswith("*/", i): depth -= 1; i += 2
                else: i += 1
            continue
        if text[i] == '"':
            i += 1
            while i < len(text):
                if text[i] == "\\": i += 2
                elif text[i] == '"': i += 1; break
                else: i += 1
            continue
        if text[i] == "'":
            close = i + 2
            if i + 1 < len(text) and text[i + 1] == "\\": close = i + 3
            if close < len(text) and text[close] == "'": i = close + 1; continue
        char = text[i]
        if char in "{([": stack.append((char, i))
        elif char in "})]":
            if not stack or stack[-1][0] != pairs[char]:
                raise SystemExit(f"{label}: unbalanced {char!r} at {i}")
            stack.pop()
        i += 1
    if stack:
        raise SystemExit(f"{label}: unclosed {stack[-1][0]!r} at {stack[-1][1]}")

check_delimiters(RUST, "ControlFlowComparison")
print("Batch 017 static verification passed: declaration context, expression normalization, jump forwarding, switch chains, breadth-first graph numbering, JSON contracts and regression fixtures are represented.")
