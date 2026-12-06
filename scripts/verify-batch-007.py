#!/usr/bin/env python3
"""Static source-to-port coverage checks for batch 007."""
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CS = ROOT / "src"
CORE = ROOT / "crates/wscompiler-core/src"
CLI = ROOT / "crates/wscompiler-cli/src/lib.rs"

emit = (CORE / "emit.rs").read_text(encoding="utf-8")
for needle in [
    "pub struct Ins",
    "pub fn runtime_size",
    "pub struct FuncRef",
    "pub struct MapOp",
    "pub struct BlobWriter",
    "pub fn compressed",
    "pub fn string",
    "pub struct Emit",
    "pub fn write",
    "pub fn function",
    "Op::FinalFunc",
    "Op::VirtualParentFunc",
    "Op::MapTryGet",
    "i32::MIN",
    "runtime_size_uses_utf8_byte_count",
]:
    assert needle in emit, f"emit.rs missing {needle!r}"

cli = CLI.read_text(encoding="utf-8")
for needle in [
    "pub struct CompileOptions",
    "pub fn parse(args:",
    "Repeated option:",
    "Missing value for",
    "The check command never writes a blob.",
    "Output cannot replace a reference input.",
    "pub enum CliCommand",
    "pub fn parse_command",
    "pub struct CompilerSettings",
    "WSCompiler.settings.json",
    "pub fn load_vanilla",
    "pub fn save_vanilla",
    "pub struct CliResult",
    "pub fn to_json_line",
    "pub fn console_diagnostic",
    "System.Text.Json",
]:
    assert needle in cli, f"wscompiler-cli missing {needle!r}"

manifest = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
assert '"crates/wscompiler-cli"' in manifest
assert 'serde_json = "1"' in manifest

core_lib = (CORE / "lib.rs").read_text(encoding="utf-8")
assert "pub mod emit;" in core_lib

# Compatibility anchors in the exact original sources.
source_emit = (CS / "WSCompiler.Core/Standalone/Emit.cs").read_text(encoding="utf-8")
for marker in [
    "public int RuntimeSize",
    "public void Compressed(int value)",
    "public static byte[] Function(IReadOnlyList<Ins> code)",
    "w.U32((uint)code.Sum(i => i.RuntimeSize))",
    "public static int Operator(int operatorIndex)",
]:
    assert marker in source_emit, f"C# Emit.cs missing {marker!r}"

source_options = (CS / "WSCompiler.Cli/CompileOptions.cs").read_text(encoding="utf-8")
for marker in [
    "Repeated option:",
    "The check command never writes a blob.",
    "Output cannot replace a reference input.",
    "Output already exists:",
]:
    assert marker in source_options, f"C# CompileOptions.cs missing {marker!r}"

source_settings = (CS / "WSCompiler.Cli/CompilerSettings.cs").read_text(encoding="utf-8")
for marker in [
    "WSCompiler.settings.json",
    "JsonNamingPolicy.CamelCase",
    "WriteIndented = true",
    "SaveVanilla",
]:
    assert marker in source_settings, f"C# CompilerSettings.cs missing {marker!r}"

# Later batches retain the CLI execution path and explicit parity gate.
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
assert "Batch 007 details" in status
assert "No byte-for-byte parity claim" in status
assert "pub fn run_with_context" in cli

print("Batch 007 static verification passed: instruction emitter and CLI contracts are represented.")
