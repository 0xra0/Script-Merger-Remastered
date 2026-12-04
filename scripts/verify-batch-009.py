#!/usr/bin/env python3
"""Static source-to-port checks for batch 009 call generation."""
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]
CS_CODEGEN = (ROOT / "src/WSCompiler.Core/Standalone/CodeGen.cs").read_text(encoding="utf-8")
CS_EXPR = (ROOT / "src/WSCompiler.Core/Standalone/CodeGenExpr.cs").read_text(encoding="utf-8")
RUST = (ROOT / "crates/wscompiler-core/src/codegen.rs").read_text(encoding="utf-8")
BYTECODE = (ROOT / "crates/wscompiler-core/src/bytecode.rs").read_text(encoding="utf-8")

required_rust = [
    "resolve_call", "gen_args", "gen_call", "gen_array_call",
    "is_writable_map_output", "gen_map_call", "gen_constructor", "invoke",
]
missing = [name for name in required_rust if not re.search(rf"\bfn\s+{name}\b", RUST)]
if missing:
    raise SystemExit(f"Missing Rust call-generation methods: {', '.join(missing)}")

for marker in [
    "Callee::Wrapped", "Callee::Global", "Callee::Method", "Callee::Array",
    "Callee::Map", "Callee::Constructor", "Receiver::Super", "Receiver::Object",
    "Op::FinalFunc", "Op::VirtualFunc", "Op::VirtualParentFunc", "Op::EntryFunc",
    "Op::ArrayPushBack", "Op::ArrayFindFirstFast", "Op::ArrayFindLastFast",
    "Op::ArrayContainsFast", "Op::ArrayRemoveFast", "Op::MapTryGet",
    "Op::Constructor", "FuncRef::CURRENT", "FuncRef::import",
    "Entry function '", "warnings: Vec<(i32, String)>",
]:
    if marker not in RUST:
        raise SystemExit(f"Rust call-generation marker missing: {marker}")

for marker in [
    "private Callee ResolveCall", "private void GenArgs", "private void GenCall",
    "private void GenArrayCall", "private bool IsWritableMapOutput",
    "private void GenMapCall", "private void GenConstructor", "private void Invoke",
    '"TryGet"', '"PushBack"', '"wrappedMethod"',
]:
    if marker not in CS_CODEGEN + CS_EXPR:
        raise SystemExit(f"C# behavioral reference marker missing: {marker}")

op_names = set(re.findall(r"^\s{4}(\w+)\s*=\s*0x", BYTECODE, re.M))
used_ops = set(re.findall(r"Op::(\w+)", RUST))
unknown = sorted(used_ops - op_names)
if unknown:
    raise SystemExit(f"Rust codegen references unknown opcodes: {unknown}")

for test in [
    "emits_global_function_calls_with_import_references_and_typed_arguments",
    "emits_virtual_method_calls_through_object_context",
    "preserves_super_parent_and_virtual_parent_dispatch_modes",
    "entry_method_calls_use_entry_opcode_and_defer_warning",
    "wrapped_class_and_global_calls_keep_their_special_targets",
    "emits_array_push_back_with_array_type_import",
    "array_contains_uses_reference_fast_path_for_variable_arguments",
    "map_try_get_requires_a_writable_exactly_typed_output",
    "resolves_struct_constructor_calls_and_emits_field_arguments",
]:
    if test not in RUST:
        raise SystemExit(f"Missing batch 009 regression test: {test}")

if "function-call code generation is pending" in RUST or "function-call type resolution is pending" in RUST:
    raise SystemExit("Unimplemented call-generation placeholder remains")

# Lightweight delimiter validation; the full compiler check remains cargo's job.
def strip_literals(text: str) -> str:
    text = re.sub(r"//[^\n]*", "", text)
    text = re.sub(r'"(?:\\.|[^"\\])*"', '""', text)
    return text

clean = strip_literals(RUST)
for left, right in (("{", "}"), ("(", ")"), ("[", "]")):
    depth = 0
    for char in clean:
        if char == left:
            depth += 1
        elif char == right:
            depth -= 1
            if depth < 0:
                raise SystemExit(f"Unbalanced delimiters: unexpected {right}")
    if depth:
        raise SystemExit(f"Unbalanced delimiters: {depth} unmatched {left}")

print("Batch 009 static verification passed: call binding, method dispatch, arrays/maps, constructors, warnings and regression cases are represented.")
