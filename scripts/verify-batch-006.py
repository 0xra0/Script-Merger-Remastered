#!/usr/bin/env python3
"""Static source-to-port coverage checks for batch 006."""
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CS = ROOT / "src/WSCompiler.Core"
RS = ROOT / "crates/wscompiler-core/src"

# BlobReferences.cs is fully represented; Compilation.cs is intentionally
# represented only through reference loading and semantic preparation.
assert (CS / "BlobReferences.cs").is_file()
assert (RS / "blob_references.rs").is_file()
assert (CS / "Compilation.cs").is_file()
assert (RS / "compiler.rs").is_file()

blob = (RS / "blob_references.rs").read_text(encoding="utf-8")
for needle in [
    "pub fn linked_symbols_blob",
    "pub fn read_blob",
    "pub fn type_ref",
    "VirtualFunc",
    "VirtualParentFunc",
    "0x80000",
    "0x4000",
    "0x8000",
    "0x20000",
    "0x10000",
    "0x200",
    "0x400",
    "invalid name reference",
    "AnnotationKind::AddMethod",
    "AnnotationKind::AddField",
]:
    assert needle in blob, f"blob_references.rs missing {needle!r}"

compiler = (RS / "compiler.rs").read_text(encoding="utf-8")
for needle in [
    "pub fn prepare_directory",
    "pub fn prepare_references",
    "pub fn prepare_references_from_sources",
    "pub fn prepare_sources",
    "Duplicates::check",
    "symbols.add_enums",
    "symbols.add_rtti_enums",
    "symbols.extend_enums",
    "symbols.add_type_names",
    "symbols.add_rtti_classes",
    "symbols.resolve_state_parents",
    "UnknownTypes::check",
    "symbols.add_members",
    "symbols.add_rtti_properties",
    "symbols.add_rtti_functions",
    "Extensions::check",
    "DefaultValues::check",
    "IncompleteClasses::check",
    "DefaultValues::auto_states",
    '"C001"',
    '"C002"',
    '"C003"',
    '"C004"',
    '"C009"',
    '"C010"',
    '"C011"',
    '"C012"',
    '"C013"',
    '"R001"',
    '"R002"',
    '"R003"',
    '"IO001"',
    '"IO002"',
]:
    assert needle in compiler, f"compiler.rs missing {needle!r}"

# Ensure the Rust public surface exposes both new modules and their main APIs.
lib = (RS / "lib.rs").read_text(encoding="utf-8")
for needle in [
    "pub mod blob_references;",
    "pub mod compiler;",
    "pub use compiler::{cancel_process, CancellationToken, CompilationReferences, CompilationResult, Compiler, PreparationResult, PreparedCompilation};",
]:
    assert needle in lib, f"lib.rs missing {needle!r}"

# Compatibility anchors from the C# implementation.
source = (CS / "BlobReferences.cs").read_text(encoding="utf-8")
for marker in [
    '"owner:"',
    '"function:"',
    '"field:"',
    '"method:"',
    "0x80000",
    "0x4000",
    "0x20000",
    "0x10000",
]:
    assert marker in source, f"C# BlobReferences source missing {marker!r}"

compilation_source = (CS / "Compilation.cs").read_text(encoding="utf-8")
for marker in [
    "No vanilla reference scripts were found.",
    "Reference must be a script folder, .ws file, or .rsblob file.",
    "No WitcherScript declarations were found.",
    "UnknownTypes.Check",
    "Extensions.Check",
    "DefaultValues.Check",
    "IncompleteClasses.Check",
    "DefaultValues.AutoStates",
]:
    assert marker in compilation_source, f"C# Compilation source missing {marker!r}"

print("Batch 006 static verification passed: blob-reference conversion and pre-assembly compiler preparation are present.")
