#!/usr/bin/env python3
"""Static source/API checks for the prefix-bytecode expression decompiler port."""
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]
RUST = ROOT / "crates/wscompiler-core/src/recovery/decompiler.rs"
source = RUST.read_text(encoding="utf-8")
module = (ROOT / "crates/wscompiler-core/src/recovery/mod.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/wscompiler-core/src/lib.rs").read_text(encoding="utf-8")
bytecode = (ROOT / "crates/wscompiler-core/src/bytecode.rs").read_text(encoding="utf-8")
csharp = (ROOT / "src/WSCompiler.Core/Recovery/Decompiler.cs").read_text(encoding="utf-8")

required = [
    "pub struct Decompiler<'a>", "pub struct RecoveredExpression", "pub struct DecompilerError",
    "pub fn decompile_expression(", "pub fn decompile_expression_bytes(",
    "fn parse_expression_core(", "fn parse_args(", "fn array_operation(",
    "fn static_array_operation(", "fn map_operation(", "fn current_owner(",
    "fn is_known_base(", "fn member_type(", "fn as_enum(", "fn binary(",
    "fn explicit(", "fn operator(", "fn format_float(", "fn quote(",
    "Bytecode expression nesting exceeds the recovery limit.",
    "Bytecode exceeds its declared runtime size.",
]
missing = [token for token in required if token not in source]
if missing:
    raise SystemExit(f"Decompiler implementation is missing: {missing}")

for marker in (
    "private Expr ParseExpressionCore()", "private Expr MapOperation(",
    "private Expr ArrayOp(", "private static Expr Binary(",
    "private static Expr Operator(", "private bool IsKnownBase(",
    "private Expr AsEnum(", "public static string FormatFloat(",
):
    if marker not in csharp:
        raise SystemExit(f"C# decompiler reference marker missing: {marker}")

for token in (
    "pub use decompiler::{decompile_expression, Decompiler, DecompilerError, RecoveredExpression};",
):
    if token not in module:
        raise SystemExit(f"Recovery module export missing: {token}")
for token in ("decompile_expression", "Decompiler", "RecoveredExpression"):
    if token not in lib:
        raise SystemExit(f"Core public export missing: {token}")

op_names = set(re.findall(r"^\s{4}(\w+)\s*=\s*0x", bytecode, re.M))
used_ops = set(re.findall(r"Op::(\w+)", source))
unknown_ops = sorted(used_ops - op_names)
if unknown_ops:
    raise SystemExit(f"Decompiler references unknown opcodes: {unknown_ops}")

for test in (
    "recovers_literals_and_exact_float_spelling",
    "recovers_byte_width_and_escaped_literals",
    "resolves_integer_enum_constants_and_keeps_unknown_enum_provenance",
    "recovers_native_operator_calls_from_final_function_opcodes",
    "preserves_operator_precedence_for_nested_prefix_expressions",
    "recovers_array_element_type_and_map_boolean_result_type",
    "rejects_expression_streams_with_missing_operands",
    "recovers_member_and_local_types_from_blob_metadata",
):
    if f"fn {test}()" not in source:
        raise SystemExit(f"Missing decompiler regression test: {test}")

# Delimiter check that ignores Rust comments, strings and character literals.
def delimiters(text: str) -> None:
    pairs = {"}": "{", ")": "(", "]": "["}
    stack = []
    index = 0
    while index < len(text):
        if text.startswith("//", index):
            newline = text.find("\n", index + 2)
            index = len(text) if newline < 0 else newline + 1
            continue
        if text.startswith("/*", index):
            index += 2
            depth = 1
            while index < len(text) and depth:
                if text.startswith("/*", index):
                    depth += 1
                    index += 2
                elif text.startswith("*/", index):
                    depth -= 1
                    index += 2
                else:
                    index += 1
            continue
        if text[index] == '"':
            index += 1
            while index < len(text):
                if text[index] == "\\":
                    index += 2
                elif text[index] == '"':
                    index += 1
                    break
                else:
                    index += 1
            continue
        if text[index] == "'":
            # Treat as a char literal only when a closing quote is nearby;
            # otherwise this is a Rust lifetime such as &'a or Decompiler<'a>.
            close = index + 1
            if close < len(text) and text[close] == "\\":
                close += 2
            else:
                close += 1
            if close < len(text) and text[close] == "'":
                index = close + 1
                continue
        character = text[index]
        if character in "{([":
            stack.append((character, index))
        elif character in "})]":
            if not stack or stack[-1][0] != pairs[character]:
                raise SystemExit(f"Unbalanced delimiter: unexpected {character} at {index}")
            stack.pop()
        index += 1
    if stack:
        opening, position = stack[-1]
        raise SystemExit(f"Unbalanced delimiter: unmatched {opening} at {position}")

delimiters(source)

if "TODO" in source or "todo!()" in source or "unimplemented!()" in source:
    raise SystemExit("Unexpected decompiler placeholder found")

print("Batch 014 static verification passed: expression opcodes, type/enum provenance, calls/operators, containers, casts, literals, limits and regression cases are represented.")
