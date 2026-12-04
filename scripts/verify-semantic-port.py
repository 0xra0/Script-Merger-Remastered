#!/usr/bin/env python3
"""Static source-to-source checks for RTTI, symbol and table foundations."""
from __future__ import annotations

import hashlib
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CS_ROOT = ROOT / "src/WSCompiler.Core/Standalone"
RS_ROOT = ROOT / "crates/wscompiler-core/src"
errors: list[str] = []

cs_rtti = (CS_ROOT / "Rtti.cs").read_text(encoding="utf-8")
rs_rtti = (RS_ROOT / "rtti.rs").read_text(encoding="utf-8")
embedded = ROOT / "crates/wscompiler-core/data/rtti.txt"
source_rtti = CS_ROOT / "rtti.txt"
if hashlib.sha256(embedded.read_bytes()).digest() != hashlib.sha256(source_rtti.read_bytes()).digest():
    errors.append("Embedded native RTTI resource differs from the original C# resource.")

for record in ("C", "P", "F", "G", "T", "E", "O"):
    if f"case '{record}'" not in cs_rtti or f"'{record}' =>" not in rs_rtti:
        errors.append(f"Slim RTTI record '{record}' is missing from one implementation.")
for tag in ("<function", "<globalFunction", "<simple ", "<class ", "<property ", "<enum ", "<option "):
    if tag not in cs_rtti or tag not in rs_rtti:
        errors.append(f"XML RTTI tag {tag!r} is missing from one implementation.")

cs_symbols = (CS_ROOT / "Symbols.cs").read_text(encoding="utf-8")
rs_symbols = (RS_ROOT / "symbols.rs").read_text(encoding="utf-8")
for kind in ("Void", "Bool", "Int", "Float", "Byte", "String", "Name", "Null", "Primitive", "Enum", "Struct", "Class", "Array", "Map"):
    if not re.search(rf"\b{kind}\b", cs_symbols) or not re.search(rf"\b{kind}\b", rs_symbols):
        errors.append(f"Type kind {kind} is missing from one implementation.")
for alias in (
    '"void"', '"bool"', '"Bool"', '"int"', '"Int32"', '"float"', '"Float"',
    '"byte"', '"Uint8"', '"string"', '"String"', '"name"', '"CName"',
    '"Uint64"', '"Int8"', '"Int16"', '"Uint16"', '"Uint32"', '"Int64"', '"Double"',
):
    if alias not in cs_symbols or alias not in rs_symbols:
        errors.append(f"Type alias {alias} is missing from one implementation.")
for api in ("add_enums", "extend_enums", "add_type_names", "resolve_state_parents", "add_members", "add_rtti_enums", "add_rtti_classes", "add_rtti_properties", "add_rtti_functions", "function_info_of", "return_type_of", "resolve", "find_field", "find_method", "is_subclass", "blob_name"):
    if not re.search(rf"pub fn {api}(?:<[^>]+>)?\s*\(", rs_symbols):
        errors.append(f"Missing Rust symbol API {api}.")

cs_tables = (CS_ROOT / "Tables.cs").read_text(encoding="utf-8")
rs_tables = (RS_ROOT / "tables.rs").read_text(encoding="utf-8")
for name, value in (("Simple", 0), ("Enum", 1), ("Class", 2), ("Array", 3), ("Handle", 7), ("Fundamental", 11), ("Map", 12)):
    if not re.search(rf"\b{name}\s*=\s*{value}\b", cs_tables) or not re.search(rf"\b{name}\s*=\s*{value}\b", rs_tables):
        errors.append(f"Type table kind {name} numeric value {value} differs or is missing.")
for api in ("name", "import_type_named", "import_type", "class_type", "import_function", "definition_type_name"):
    if not re.search(rf"pub fn {api}(?:<[^>]+>)?\s*\(", rs_tables):
        errors.append(f"Missing Rust table API {api}.")

cs_unknown = (CS_ROOT / "UnknownTypes.cs").read_text(encoding="utf-8") + (CS_ROOT / "Symbols.cs").read_text(encoding="utf-8")
rs_unknown = (RS_ROOT / "unknown_types.rs").read_text(encoding="utf-8") + (RS_ROOT / "symbols.rs").read_text(encoding="utf-8")
for diagnostic in (
    "Unknown type", "could not be created", "Could not create property for variable",
    "Generic set<T> is not supported", "map:2,0,", "array:2,0,",
):
    if diagnostic not in cs_unknown or diagnostic not in rs_unknown:
        errors.append(f"Unknown-type diagnostic/format {diagnostic!r} is missing from one implementation.")

if errors:
    print("Semantic port verification failed:", file=sys.stderr)
    print("\n".join(errors), file=sys.stderr)
    raise SystemExit(1)

lines = embedded.read_text(encoding="utf-8").splitlines()
counts = {kind: sum(1 for line in lines if len(line) >= 3 and line[0] == kind) for kind in "CPFGTEO"}
print(
    "Semantic port verification passed: exact embedded RTTI resource; "
    + ", ".join(f"{key}={value}" for key, value in counts.items())
    + "; matching type aliases, symbol APIs, type-kind values and diagnostic templates."
)
