#!/usr/bin/env python3
"""Static source/API checks for ScriptWriter and BlobDecompiler recovery."""
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
WRITER = (ROOT / "crates/wscompiler-core/src/recovery/script_writer.rs").read_text(encoding="utf-8")
RECOVER = (ROOT / "crates/wscompiler-core/src/recovery/blob_decompiler.rs").read_text(encoding="utf-8")
MODULE = (ROOT / "crates/wscompiler-core/src/recovery/mod.rs").read_text(encoding="utf-8")
LIB = (ROOT / "crates/wscompiler-core/src/lib.rs").read_text(encoding="utf-8")
BLOB = (ROOT / "crates/wscompiler-core/src/script_blob.rs").read_text(encoding="utf-8")
CS_WRITER = (ROOT / "src/WSCompiler.Core/Recovery/ScriptWriter.cs").read_text(encoding="utf-8")
CS_MODULE = (ROOT / "src/WSCompiler.Core/Recovery/RecoveredModule.cs").read_text(encoding="utf-8")

required_writer = [
    "pub struct ScriptDocument", "pub struct ScriptWriter", "pub fn write<\'a>(",
    "pub fn label(", "pub fn format_type(", "scripts\\\\all.ws", "scripts\\\\types.ws",
    "scripts\\\\classes\\\\", "scripts\\\\functions.ws",
    "scripts\\\\annotations\\\\", "REDkit build", "write_enum(",
    "write_struct(", "write_class(", "write_defaults(", "write_property(",
    "write_function(", "KNOWN_FUNCTION_FLAGS", "FUNC_STORY_SCENE",
    "FUNC_CLEANUP", "FUNC_REWARD", "PARAM_OUT", "PARAM_OPTIONAL",
    "decompile_body(function, depth + 1)", "This function could not be decompiled",
    "unknown:X", "DefaultSource::new(blob, reference_declarations)",
]
missing = [marker for marker in required_writer if marker not in WRITER]
if missing:
    raise SystemExit(f"ScriptWriter Rust implementation missing: {missing}")

required_recovery = [
    "pub struct BlobDecompiler", "pub fn recover(", "pub fn recover_with_enums(",
    "ScriptBlob::from_bytes(data, identity.clone())", "with_automatic_bindings_required(true)",
    "inspect_function(&blob, &mut decoder, function)", "Op::StringConst", "Op::NameConst",
    "check_literal(", "The function's control flow could not be fully recovered.",
    "The class contains unsupported declaration flags.",
    "The struct contains unsupported declaration flags.",
    "The field contains metadata that cannot be faithfully exported.",
    "The function contains unsupported declaration flags.",
    "RecoveryRequirement::CompiledOutput", "declaration.binary_defaults",
    "declaration.requires_binary_defaults", "Symbols::class_key(declaration)",
    "The recovered annotation has no matching compiled declaration.",
    "restore_function_flags(declaration, function.flags)",
    "specifiers.is_story_scene", "specifiers.is_cleanup", "specifiers.is_reward",
]
missing = [marker for marker in required_recovery if marker not in RECOVER]
if missing:
    raise SystemExit(f"BlobDecompiler Rust implementation missing: {missing}")

for marker in (
    "pub use blob_decompiler::{BlobDecompiler, RecoveryError};",
    "pub use script_writer::{ScriptDocument, ScriptWriter, ScriptWriteError};",
):
    if marker not in MODULE:
        raise SystemExit(f"Recovery public exports missing: {marker}")
for marker in ("BlobDecompiler", "ScriptDocument", "ScriptWriter", "RecoveryError"):
    if marker not in LIB:
        raise SystemExit(f"Crate-level recovery export missing: {marker}")
if "PartialEq, Eq, Hash" not in BLOB[BLOB.index("pub enum FunctionKind") - 80:BLOB.index("pub enum FunctionKind")]:
    raise SystemExit("FunctionKind must implement Hash for compiled annotation matching")

for marker in (
    "public static List<ScriptDocument> Write(", "private static void WriteEnum(",
    "private static void WriteStruct(", "private static void WriteClass(",
    "private static void WriteDefaults(", "private static void WriteProperty(",
    "private static void WriteFunction(", "public static string Label(",
):
    if marker not in CS_WRITER:
        raise SystemExit(f"C# ScriptWriter reference marker missing: {marker}")
for marker in (
    "public static RecoveredModule Recover(", "CheckLiteral(",
    "The function's control flow could not be fully recovered.",
    "The recovered annotation has no matching compiled declaration.",
):
    if marker not in CS_MODULE:
        raise SystemExit(f"C# BlobDecompiler reference marker missing: {marker}")

for test in (
    "writes_combined_and_separate_type_and_class_documents",
    "writes_annotations_and_preserves_unknown_function_flags_as_comments",
    "label_uses_content_parent_and_windows_separators",
):
    if f"fn {test}()" not in WRITER:
        raise SystemExit(f"Missing ScriptWriter regression test: {test}")
for test in ("rejects_literals_that_cannot_round_trip", "recovers_a_valid_empty_compiled_blob"):
    if f"fn {test}()" not in RECOVER:
        raise SystemExit(f"Missing BlobDecompiler regression test: {test}")
if "todo!()" in WRITER + RECOVER or "unimplemented!()" in WRITER + RECOVER:
    raise SystemExit("Unexpected recovery placeholder found")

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

check_delimiters(WRITER, "ScriptWriter")
check_delimiters(RECOVER, "BlobDecompiler")
print("Batch 016 static verification passed: document grouping, declaration/function export, defaults, annotations, literal checks, conservative recovery, compiled metadata restoration and regression fixtures are represented.")
