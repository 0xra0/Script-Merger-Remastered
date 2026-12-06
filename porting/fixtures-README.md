# Differential fixtures

No original C# golden fixtures were included in the uploaded archive. Capture
fixtures from the C# reference before marking any subsystem byte-compatible.

Recommended initial fixture groups:

- Parser fixtures covering declarations, annotations, generic types, defaults,
  declaration-only mode, dependency-inspection recovery, every statement form,
  expression precedence/associativity, malformed syntax and diagnostic lines.

- Valid `.rsblob` samples covering enums, structs, classes, methods, globals,
  annotations, imports, nested defaults, type tables and function references.
- Malformed `.rsblob` files: short header, invalid table pointer, invalid name
  index, truncated varint/string/code, invalid counts and deeply nested defaults.
- Bytecode snippets covering every opcode operand signature, runtime-size
  override, signed 16-bit operand, float, string and jump offset.
- Compiler inputs and outputs: valid/invalid `.ws`, `.rsblob` bytes, diagnostics,
  warnings and stable ordering.
- Engine fixtures: load-order permutations, XML overrides, bundle indexes,
  merge plans, conflict selections and transactional rollback cases.
- Bundle-listing cache fixtures: native POTATO70 table identity and a non-POTATO fallback bundle, with the schema-4 JSON entry shared in both C#→Rust and Rust→C# directions.

Each fixture record must include the C# source revision, .NET SDK/runtime,
command/API used, input SHA-256, expected output SHA-256 and any expected
normalized diagnostics. Keep binary fixtures unmodified.
