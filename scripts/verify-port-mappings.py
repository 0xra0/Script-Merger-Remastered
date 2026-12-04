#!/usr/bin/env python3
"""Static parity checks for mechanically enumerable C# -> Rust tables."""
from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
errors: list[str] = []

csharp_bytecode = (ROOT / "src/WSCompiler.Core/Bytecode.cs").read_text(encoding="utf-8")
rust_bytecode = (ROOT / "crates/wscompiler-core/src/bytecode.rs").read_text(encoding="utf-8")
cs_enum = re.search(r"public enum Op\s*:\s*byte\s*\{(.*?)\n\}", csharp_bytecode, re.S)
rs_enum = re.search(r"pub enum Op\s*\{(.*?)\n\}", rust_bytecode, re.S)
if not cs_enum or not rs_enum:
    errors.append("Could not locate C# or Rust opcode enum.")
else:
    cs_ops = [(name, int(value, 16)) for name, value in re.findall(r"(\w+)\s*=\s*(0x[0-9A-Fa-f]+)", cs_enum.group(1))]
    rs_ops = [(name, int(value, 16)) for name, value in re.findall(r"(\w+)\s*=\s*(0x[0-9A-Fa-f]+)", rs_enum.group(1))]
    if cs_ops != rs_ops:
        errors.append(f"Opcode enum mismatch: C# {len(cs_ops)} entries, Rust {len(rs_ops)} entries.")

cs_operators = (ROOT / "src/WSCompiler.Core/Operators.cs").read_text(encoding="utf-8")
rs_operators = (ROOT / "crates/wscompiler-core/src/operators.rs").read_text(encoding="utf-8")
cs_names_block = re.search(r"private static readonly string\[\] Names\s*=\s*\[(.*?)\n\s*\];", cs_operators, re.S)
rs_names_block = re.search(r"const NAMES: &\[&str\]\s*=\s*&\[(.*?)\n\];", rs_operators, re.S)
if not cs_names_block or not rs_names_block:
    errors.append("Could not locate C# or Rust operator name table.")
else:
    cs_names = re.findall(r'"([^"]*)"', cs_names_block.group(1))
    rs_names = re.findall(r'"([^"]*)"', rs_names_block.group(1))
    if cs_names != rs_names:
        first = next((i for i, pair in enumerate(zip(cs_names, rs_names)) if pair[0] != pair[1]), min(len(cs_names), len(rs_names)))
        errors.append(f"Operator name table mismatch at index {first}: C# {len(cs_names)}, Rust {len(rs_names)}.")

cs_precedence = (ROOT / "src/WSCompiler.Core/Precedence.cs").read_text(encoding="utf-8")
rs_precedence = (ROOT / "crates/wscompiler-core/src/precedence.rs").read_text(encoding="utf-8")
cs_values = dict((name, int(value)) for name, value in re.findall(r"\b(Assign|Or|And|BitOr|BitXor|BitAnd|Equality|Relational|Additive|Multiplicative|Unary|Primary)\s*=\s*(\d+)", cs_precedence))
rs_values = dict((name, int(value)) for name, value in re.findall(r"pub const fn (\w+)\(\) -> i32\s*\{\s*(\d+)\s*\}", rs_precedence))
name_map = {"Assign":"assign", "Or":"or", "And":"and", "BitOr":"bit_or", "BitXor":"bit_xor", "BitAnd":"bit_and", "Equality":"equality", "Relational":"relational", "Additive":"additive", "Multiplicative":"multiplicative", "Unary":"unary", "Primary":"primary"}
for cs_name, rs_name in name_map.items():
    if cs_values.get(cs_name) != rs_values.get(rs_name):
        errors.append(f"Precedence mismatch for {cs_name}: C# {cs_values.get(cs_name)}, Rust {rs_values.get(rs_name)}.")

cs_lexer = (ROOT / "src/WSCompiler.Core/Standalone/Lexer.cs").read_text(encoding="utf-8")
rs_lexer = (ROOT / "crates/wscompiler-core/src/lexer.rs").read_text(encoding="utf-8")
cs_puncts_block = re.search(r"private static readonly string\[\] Puncts\s*=\s*\[(.*?)\n\s*\];", cs_lexer, re.S)
rs_puncts_block = re.search(r"const PUNCTS: &\[&str\]\s*=\s*&\[(.*?)\n\];", rs_lexer, re.S)
if not cs_puncts_block or not rs_puncts_block:
    errors.append("Could not locate C# or Rust punctuation table.")
else:
    cs_puncts = re.findall(r'"([^"\\]*(?:\\.[^"\\]*)*)"', cs_puncts_block.group(1))
    rs_puncts = re.findall(r'"([^"\\]*(?:\\.[^"\\]*)*)"', rs_puncts_block.group(1))
    if cs_puncts != rs_puncts:
        errors.append("Lexer punctuation table or longest-match order differs from C#.")

cs_tok = re.search(r"public enum TokKind\s*\{(.*?)\}", cs_lexer, re.S)
rs_tok = re.search(r"pub enum TokKind\s*\{(.*?)\n\}", rs_lexer, re.S)
if not cs_tok or not rs_tok:
    errors.append("Could not locate C# or Rust token-kind enum.")
else:
    cs_kinds = re.findall(r"\b(Ident|Int|Float|Str|Name|Punct|Eof)\b", cs_tok.group(1))
    rs_kinds = re.findall(r"^\s*(Ident|Int|Float|Str|Name|Punct|Eof),?\s*$", rs_tok.group(1), re.M)
    if cs_kinds != rs_kinds:
        errors.append(f"Token-kind enum mismatch: C# {cs_kinds}, Rust {rs_kinds}.")

if errors:
    print("Port mapping verification failed:", file=sys.stderr)
    print("\n".join(errors), file=sys.stderr)
    raise SystemExit(1)

print(f"Port mapping verification passed: {len(cs_ops)} opcodes, {len(cs_names)} operator names, {len(cs_values)} precedence values and {len(cs_puncts)} lexer punctuators, with matching token kinds.")
