#!/usr/bin/env python3
"""Static source-to-port coverage checks for batch 005 semantic validation."""
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CS = ROOT / "src/WSCompiler.Core"
RS = ROOT / "crates/wscompiler-core/src"

pairs = {
    "src/WSCompiler.Core/Standalone/Duplicates.cs": "duplicates.rs",
    "src/WSCompiler.Core/Standalone/IncompleteClasses.cs": "incomplete_classes.rs",
    "src/WSCompiler.Core/Standalone/DefaultValues.cs": "default_values.rs",
    "src/WSCompiler.Core/Standalone/Extensions.cs": "extensions.rs",
    "src/WSCompiler.Core/NameCollisions.cs": "name_collisions.rs",
}
for source, target in pairs.items():
    assert (ROOT / source).is_file(), f"missing C# source: {source}"
    assert (RS / target).is_file(), f"missing Rust port: {target}"

checks = {
    "duplicates.rs": ["pub fn check", "Duplicate declaration", "Symbols::class_key", "is_import"],
    "incomplete_classes.rs": ["pub fn check", "CCommonGame", "missing functions!", "inherited", "by_class.reverse"],
    "default_values.rs": ["pub fn to_node", "pub fn check", "pub fn auto_states", "autoState", "is_number", "is not a struct"],
    "extensions.rs": ["pub fn check", "add_fields", "add_methods", "replace_globals", "replace_methods", "wrap_methods", "wrappedMethod"],
    "name_collisions.rs": ["pub fn hash", "pub fn find", "2_166_136_261", "16_777_619", "N001", "Engine name hash collision"],
}
for filename, needles in checks.items():
    text = (RS / filename).read_text(encoding="utf-8")
    for needle in needles:
        assert needle in text, f"{filename}: missing required implementation marker {needle!r}"

# The compatibility-critical diagnostic strings must match the C# source text.
message_pairs = [
    ("Standalone/Duplicates.cs", "Duplicate declaration '{key[(key.IndexOf(':') + 1)..]}' (also in {declarations[key]})."),
    ("Standalone/IncompleteClasses.cs", "Class {decl.Name} is not marked as abstract, but has missing functions!"),
    ("Standalone/DefaultValues.cs", "this default value isn't supported"),
    ("Standalone/Extensions.cs", "@wrapMethod Wrapper '{subject}' must contain a 'wrappedMethod' token."),
    ("NameCollisions.cs", "Engine name hash collision 0x{hash:X8}"),
]
for relative, marker in message_pairs:
    source = (CS / relative).resolve().read_text(encoding="utf-8")
    assert marker in source, f"C# source no longer contains expected diagnostic marker: {relative}: {marker}"

lib = (RS / "lib.rs").read_text(encoding="utf-8")
for module in ("default_values", "duplicates", "extensions", "incomplete_classes", "name_collisions"):
    assert f"pub mod {module};" in lib, f"module {module} is not exported"

print("Batch 005 static verification passed: 5 C# components have Rust counterparts, required APIs, and diagnostic templates.")
