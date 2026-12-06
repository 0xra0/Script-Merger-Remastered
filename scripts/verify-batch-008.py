#!/usr/bin/env python3
"""Static source/API checks for the first function-codegen port batch."""
from pathlib import Path
import re

root = Path(__file__).resolve().parents[1]
source = (root / "src/WSCompiler.Core/Standalone/CodeGen.cs").read_text(encoding="utf-8")
expr_source = (root / "src/WSCompiler.Core/Standalone/CodeGenExpr.cs").read_text(encoding="utf-8")
rust = (root / "crates/wscompiler-core/src/codegen.rs").read_text(encoding="utf-8")
lib = (root / "crates/wscompiler-core/src/lib.rs").read_text(encoding="utf-8")
bytecode = (root / "crates/wscompiler-core/src/bytecode.rs").read_text(encoding="utf-8")

required = [
    "collect_locals", "gen_statement", "loop_body", "gen_switch", "finish",
    "resolve_ident", "type_of", "is_variable", "gen_statement_expr", "gen_as",
    "gen_known_enum_constant", "gen_enum_constant", "gen_member", "gen_unary",
    "gen_binary", "gen_assign", "plan_binary", "convert_instructions",
    "is_implicit", "is_explicit_only", "gen_import_call",
]
missing = [name for name in required if not re.search(rf"\bfn\s+{name}\b", rust)]
if missing:
    raise SystemExit(f"Missing Rust codegen methods: {', '.join(missing)}")

for token in ("pub mod codegen;", "pub struct FunctionCompiler", "pub struct CompiledBody"):
    if token not in (lib + rust):
        raise SystemExit(f"Missing Rust module/API token: {token}")

# Every referenced opcode must exist in the canonical Rust enum.
op_names = set(re.findall(r"^\s{4}(\w+)\s*=\s*0x", bytecode, re.M))
used_ops = set(re.findall(r"Op::(\w+)", rust))
unknown_ops = sorted(used_ops - op_names)
if unknown_ops:
    raise SystemExit(f"Unknown Rust opcode names: {unknown_ops}")

# Check the C# source constructs represented by this first backend stage.
for marker in ("CollectLocalsIn", "GenSwitch", "private List<Ins> Finish", "ConvertInstructions", "PlanBinary", "GenAssign"):
    if marker not in source + expr_source:
        raise SystemExit(f"C# reference marker missing: {marker}")

# Batch 008's expression backend is extended by batch 009; call support is
# verified separately in verify-batch-009.py.
if "function-call code generation is pending" in rust or "function-call type resolution is pending" in rust:
    raise SystemExit("Batch 008 call-generation placeholder remains after batch 009")

# Cheap delimiter sanity check after removing comments and string literals.
def strip_literals(text: str) -> str:
    text = re.sub(r'//[^\\n]*', '', text)
    text = re.sub(r'"(?:\\\\.|[^"\\\\])*"', '""', text)
    return text
clean = strip_literals(rust)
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

print("Batch 008 static verification passed: statement/control-flow generation, jump fixups, local collection, type conversion and base expression paths are represented.")
