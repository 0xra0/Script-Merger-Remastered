#!/usr/bin/env python3
"""Static parity checks for the WitcherScript parser's enumerable grammar tables."""
from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CS = (ROOT / "src/WSCompiler.Core/Standalone/Parser.cs").read_text(encoding="utf-8")
RS = (ROOT / "crates/wscompiler-core/src/parser.rs").read_text(encoding="utf-8")
errors: list[str] = []


def quoted_values(source: str) -> list[str]:
    return re.findall(r'"([^"\\]*(?:\\.[^"\\]*)*)"', source)


def extract_block(source: str, marker: str, opening: str = "[", closing: str = "]") -> str | None:
    start = source.find(marker)
    if start < 0:
        return None
    equals = source.find("=", start)
    if equals < 0:
        return None
    start = source.find(opening, equals)
    if start < 0:
        return None
    depth = 0
    in_string = False
    escaped = False
    for index in range(start, len(source)):
        char = source[index]
        if in_string:
            if escaped:
                escaped = False
            elif char == "\\":
                escaped = True
            elif char == '"':
                in_string = False
            continue
        if char == '"':
            in_string = True
        elif char == opening:
            depth += 1
        elif char == closing:
            depth -= 1
            if depth == 0:
                return source[start + 1:index]
    return None


def nested_string_lists(block: str) -> list[list[str]]:
    result: list[list[str]] = []
    depth = 0
    start = -1
    in_string = False
    escaped = False
    for index, char in enumerate(block):
        if in_string:
            if escaped:
                escaped = False
            elif char == "\\":
                escaped = True
            elif char == '"':
                in_string = False
            continue
        if char == '"':
            in_string = True
        elif char == "[":
            depth += 1
            if depth == 1:
                start = index
        elif char == "]":
            if depth == 1 and start >= 0:
                result.append(quoted_values(block[start:index + 1]))
                start = -1
            depth -= 1
    return result


cs_assign = extract_block(CS, "AssignOps")
rs_assign = extract_block(RS, "ASSIGN_OPS")
if cs_assign is None or rs_assign is None:
    errors.append("Could not locate assignment-operator tables.")
elif quoted_values(cs_assign) != quoted_values(rs_assign):
    errors.append("Assignment-operator order differs from C#.")

cs_binary = extract_block(CS, "BinaryLevels")
rs_binary = extract_block(RS, "BINARY_LEVELS")
if cs_binary is None or rs_binary is None:
    errors.append("Could not locate binary-precedence tables.")
else:
    cs_levels = nested_string_lists(cs_binary)
    rs_levels = nested_string_lists(rs_binary)
    if cs_levels != rs_levels:
        errors.append(f"Binary-precedence levels differ: C# {cs_levels}, Rust {rs_levels}.")

# Check that all declaration specifiers recognized by C# are recognized by Rust.
cs_spec_start = CS.find("private static bool ApplySpecifier")
rs_spec_start = RS.find("fn apply_specifier(")
if cs_spec_start < 0 or rs_spec_start < 0:
    errors.append("Could not locate declaration-specifier handlers.")
else:
    cs_spec = CS[cs_spec_start:]
    rs_spec = RS[rs_spec_start:]
    cs_words = re.findall(r'case\s+"([^"]+)"', cs_spec)
    rs_words = re.findall(r'"([^"]+)"\s*=>', rs_spec)
    rs_words = [word for word in rs_words if word not in {"private", "protected", "public"}]
    if cs_words != rs_words:
        errors.append(f"Declaration specifier order differs: C# {cs_words}, Rust {rs_words}.")
    for visibility in ("private", "protected", "public"):
        if f'"{visibility}"' not in cs_spec or f'"{visibility}"' not in rs_spec:
            errors.append(f"Visibility specifier {visibility} is missing from one implementation.")

for api in ("parse_source", "inspect_dependencies", "parse_expr"):
    if not re.search(rf"pub fn {api}\s*\(", RS):
        errors.append(f"Missing public Rust parser API: {api}.")

for kind in ("AddField", "AddMethod", "WrapMethod", "ReplaceMethod"):
    if kind not in CS or kind not in RS:
        errors.append(f"Annotation kind {kind} is missing from one implementation.")

if errors:
    print("Parser port verification failed:", file=sys.stderr)
    print("\n".join(errors), file=sys.stderr)
    raise SystemExit(1)

print(
    "Parser port verification passed: "
    f"{len(quoted_values(cs_assign or ''))} assignment operators, "
    f"{len(cs_levels) if cs_binary is not None else 0} binary precedence levels, "
    "and matching declaration specifiers/annotation kinds."
)
