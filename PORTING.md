# C# to Rust port contract

The Rust implementation is a native replacement for Script Merger Remastered.
The desktop UI is built with **egui/eframe**; no WinForms compatibility layer is
planned. The existing C# tree is retained as the behavioral reference until the
Rust implementation passes the differential suite.

## Non-negotiable compatibility rules

1. Preserve the original Witcher 3 data formats, parser rules, merge decisions,
   validation order, diagnostics, sorting rules and failure behavior.
2. For deterministic binary outputs, compare the complete byte sequence, not
   decoded structures or file sizes. `.rsblob` output must be byte-identical.
3. For deterministic text outputs, compare UTF-8 bytes, including line endings,
   whitespace, ordering and final newline.
4. Preserve stable JSON contracts used by the UI and tools: property names,
   omission/null behavior, numeric representation and array ordering.
5. Preserve path normalization and case rules explicitly. Do not substitute
   host-platform defaults for the original Windows behavior without a tested
   compatibility shim.
6. Do not mark a subsystem complete merely because it compiles. It is complete
   only after C# golden fixtures and Rust results agree, or a documented,
   intentional platform-only difference is approved.
7. Never write to game/mod files from a UI placeholder. Destructive operations
   become available only after the corresponding engine workflow and rollback
   behavior are ported and tested.

## Architecture target

- `crates/wscompiler-core`: WitcherScript lexer/parser, AST, RTTI, symbols,
  validation, bytecode emission, assembler, `.rsblob` I/O, decompiler and recovery.
- `crates/wscompiler-cli`: WSCompiler command-line option/settings/result contracts, compile/check execution, JSON/console diagnostics and transactional output writing.
- `crates/smr-engine`: filesystem/indexing, load order, XML and bundle analysis,
  merge planning, transactional writes, blob merging, workflows and tool
  process contracts. This crate must not depend on egui.
- `crates/smr-app`: native desktop UI using egui/eframe. It owns presentation,
  dialogs, settings UI, progress display and command dispatch only.

## Differential verification

For every ported subsystem:

- Preserve the C# input fixture and its expected output.
- Run both implementations over the same fixture set.
- Compare full output bytes and normalized diagnostic records.
- Include malformed/truncated inputs and boundary values.
- Record fixture provenance and C# runtime/commit in `porting/fixtures/README.md`.
- Do not regenerate expected outputs from the Rust implementation.

The uploaded archive contains no C# test project or captured golden output set.
The initial batches therefore add unit-level Rust tests and pin the original
source tree with SHA-256 hashes. Differential fixtures still need to be
captured by running the C# reference on a machine with the .NET 8 SDK. Batch 004
also pins the embedded RTTI resource byte-for-byte and tests the C# canonical
slim-writer group order; these tests have been authored but cannot be executed
until the Rust toolchain is available.

## Port sequence

1. Binary formats and shared primitives.
2. Compiler frontend: lexer, parser, AST and source decoding.
3. Compiler semantics: RTTI, symbol tables, enum/type/member resolution,
   diagnostics, duplicate/incomplete-class checks, default validation, annotation extensions and engine name collisions (semantic foundations are in batches 004–005).
4. Compiler backend: code generation, assembler and CLI (name-collision diagnostics are ported in batch 005).
5. Decompiler/recovery: bytecode decode, control-flow comparison, script
   reconstruction and source writing (the core control-flow comparison port is in Batch 017).
6. Engine primitives: paths, hashes, process contracts, bundle readers and
   XML readers.
7. Mod indexing, load order, script symbol cache and dependency analysis.
8. XML override conflicts, coverage and diagnostics (Batch 049 ports equipment-variant category/rule interaction analysis; Batch 050 adds exact two-source definition/extension ordering diagnostics; Batch 051 ports shared XML winner policy and pairwise variant load-order resolution; Batch 052 adds resource parsing and Batch 053 adds per-mod declaration aggregation. Cross-mod conflict analysis is partially implemented in Batch 054; Batch 055 adds the XML conflict tooltip and priority-explanation layer; Batch 056 adds POTATO70 index reading and resource extraction for both observed record layouts; Batch 057 adds the schema-4 listing cache and bounded parallel scan coordinator; Batch 058 adds ToolJobContext, process contracts and the native bundle-resource adapter; Batch 059 adds native ProcessRunner execution, concurrent stream draining, timeout/cancellation and process-tree termination. VanillaBundleIndex is ported in Batch 096 with sampled fingerprints and cached listing reuse; live ModFileIndex integration, .NET normalization and legacy-encoding compatibility remain pending).
9. Merge planner, inventory, transactional output and reconciliation (the executable declaration/member planner, related loose-file selection, compile closure and iterative loose-caller inclusion are in Batch 022; verified candidate building is in Batch 023; vanilla baseline persistence is in Batch 024; saved-plan persistence is in Batch 025; a partial persistent readiness-result cache is in Batch 026; a read-only XML inventory projection and safe unregistered-output discovery are in Batch 027; XmlSerializer-shaped inventory writing, BlobMergeState preservation, source-hash backfill and recoverable save are in Batch 028; moved-source resolution and non-mutating lifecycle change detection are in Batch 029; ordinary-merge adoption and ownership/hash guards are in Batch 030; resolved-selection preflight and symbol-output indexing are in Batch 031; resolved-input conflict selection and fixed-point linked conflict grouping are in Batch 032; live scanner integration, conflict-choice execution and transaction remain pending).
10. Blob merge preflight, semantic comparison, conflict selection, artifacts,
    workspace lifecycle and recovered-script handling (round-trip-verified method-body comparison, persistent artifacts and compiler-reference discovery are implemented in Batches 018–019; merge-plan contracts and safe cached-plan composition begin in Batch 020; the first executable merge planner is in Batch 022).
11. Application workflows, settings migration, update checks and external tools.
12. egui feature screens, keyboard shortcuts, theme/accessibility and platform
    integrations.
13. End-to-end parity, Linux/Windows packaging and release validation.

Batch notes: `porting/batches/001.md` through `porting/batches/121.md` record
source coverage, implementation details and outstanding validation for each
incremental port.

## Build

Install a current stable Rust toolchain, then run:

```sh
cargo fmt --all -- --check
cargo check --workspace --all-targets
cargo test --workspace --no-fail-fast
cargo run -p wscompiler-cli --bin wscompiler -- --help
cargo run -p smr-app
```

The initial batches were authored in an environment without `rustc`, `cargo`
or the .NET SDK. The commands above have **not** been executed in that
 environment; validation status is recorded in `PORT_STATUS.md`.
