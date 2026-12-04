#!/usr/bin/env python3
"""Static source-to-port checks for batch 010 .rsblob assembly."""
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]
CS = (ROOT / "src/WSCompiler.Core/Standalone/Assembler.cs").read_text(encoding="utf-8")
RUST = (ROOT / "crates/wscompiler-core/src/assembler.rs").read_text(encoding="utf-8")
CODEGEN = (ROOT / "crates/wscompiler-core/src/codegen.rs").read_text(encoding="utf-8")
SCRIPT_BLOB = (ROOT / "crates/wscompiler-core/src/script_blob.rs").read_text(encoding="utf-8")

required_rust = [
    "pub fn assemble_prepared", "pub fn assemble(", "pub struct AssemblyFailure", "fn run(", "fn class_order(",
    "fn method_plans(", "fn plan_free(", "fn compile(", "fn enum_definition(",
    "fn property(", "fn class_property(", "fn default_values(",
    "fn struct_definition(", "fn class_definition(",
    "fn function_definitions(", "fn function_definition(",
    "fn write_default(", "fn write_default_node(", "fn write_struct(",
]
missing = [marker for marker in required_rust if marker not in RUST]
if missing:
    raise SystemExit(f"Missing assembler methods/API: {', '.join(missing)}")

for marker in [
    "0x7fff_ffff", "writer.string(\"x64\")", "writer.string(\"1048625\")",
    "0x7ea5_4400", "0x045e_e5ed", "writer.string(\"Release\")",
    "if declaration.parent.is_none() {",
    "0x80000", "0x100000", "0x40000", "0x20000", "0x80000 | 0x2 | 0x8",
    "writer.compressed(0)", "let table_offset = writer.len()",
    "writer.u32(table_offset as u32)", "Emit::function", "DefaultValues::to_node",
    "ScriptBlob::from_bytes", "FunctionCompileError::Multiple", "FunctionCompileError::Single",
]:
    if marker not in RUST:
        raise SystemExit(f"Missing assembler behavior marker: {marker}")

for marker in [
    "private byte[] Run", "private List<(string File, ClassDecl Decl)> ClassOrder",
    "private List<FunctionPlan> MethodPlans", "private void PlanFree",
    "private void Compile(FunctionPlan", "private (int Name, List<(int Name, int Value)> Members) EnumDefinition",
    "private PropDef Property", "private static int FieldFlags", "private PropDef ClassProperty",
    "private List<DefaultDef> DefaultValues", "private (int, int, List<PropDef>, List<DefaultDef>) StructDefinition",
    "private byte[] ClassDefinition", "private List<FuncDef> FunctionDefinitions",
    "private FuncDef FunctionDefinition", "private void WriteDefaultNode",
    "private void WriteStruct", "private static void WriteFunction",
]:
    if marker not in CS:
        raise SystemExit(f"C# assembler reference marker missing: {marker}")

for test in [
    "emits_a_valid_empty_rsblob_with_the_original_header_and_name_table_pointer",
    "preserves_enum_struct_class_and_function_section_shapes",
    "class_order_emits_parent_before_child_and_preserves_sibling_order",
    "source_default_replaces_binary_default_without_moving_its_slot",
    "assembly_failure_keeps_deferred_warnings_separate_from_errors",
]:
    if test not in RUST:
        raise SystemExit(f"Missing assembler regression test: {test}")

if "not-yet-ported code generator" in (ROOT / "crates/wscompiler-core/src/compiler.rs").read_text(encoding="utf-8"):
    raise SystemExit("Stale compiler preparation comment still says backend is not ported")
if "The returned\n    /// `PreparedCompilation` is ready for the not-yet-ported code generator." in (ROOT / "crates/wscompiler-core/src/compiler.rs").read_text(encoding="utf-8"):
    raise SystemExit("Stale PreparedCompilation documentation")

# Lightweight delimiter validation; cargo remains the authoritative parser/type checker.
def strip_literals(text: str) -> str:
    text = re.sub(r"//[^\n]*", "", text)
    text = re.sub(r'"(?:\\.|[^"\\])*"', '""', text)
    return text

for path, source in [("assembler.rs", RUST), ("codegen.rs", CODEGEN)]:
    clean = strip_literals(source)
    for left, right in (("{", "}"), ("(", ")"), ("[", "]")):
        depth = 0
        for char in clean:
            if char == left:
                depth += 1
            elif char == right:
                depth -= 1
                if depth < 0:
                    raise SystemExit(f"{path}: unexpected {right}")
        if depth:
            raise SystemExit(f"{path}: {depth} unmatched {left}")

for marker in ["fn read_function(", "fn read_properties(", "fn read_defaults(", "let table_at"]:
    if marker not in SCRIPT_BLOB:
        raise SystemExit(f"Blob reader reference marker missing: {marker}")

print("Batch 010 static verification passed: assembler planning, declaration sections, function serialization, defaults, name table and round-trip reader integration are represented.")
