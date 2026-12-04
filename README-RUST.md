# Script Merger Remastered — Rust port

This repository now contains an initial Rust workspace targeting a native
**egui/eframe** desktop application.

The port is incremental. The original C# implementation is retained in `src/`
as the behavior and output reference. See:

- [`PORTING.md`](PORTING.md) — architecture and byte-for-byte parity contract.
- [`PORT_STATUS.md`](PORT_STATUS.md) — exact implementation and validation status.
- [`REMAINING-port.md`](REMAINING-port.md) — original C# files not yet ported.
- [`porting/batches/001.md`](porting/batches/001.md) — initial foundations.
- [`porting/batches/003.md`](porting/batches/003.md) — WitcherScript parser port.
- [`porting/batches/004.md`](porting/batches/004.md) — RTTI, symbols, type resolution and compiler tables.
- [`porting/batches/005.md`](porting/batches/005.md) — semantic validation and name-collision diagnostics.
- [`porting/batches/006.md`](porting/batches/006.md) — blob-reference extraction and pre-assembly compiler preparation.
- [`porting/batches/007.md`](porting/batches/007.md) — VM instruction emitter and CLI contracts.
- [`porting/batches/008.md`](porting/batches/008.md) — function statement and expression code generation.
- [`porting/batches/009.md`](porting/batches/009.md) — function/method dispatch, array/map calls and struct constructors.
- [`porting/batches/010.md`](porting/batches/010.md) — `.rsblob` assembler and declaration serialization.
- [`porting/batches/011.md`](porting/batches/011.md) — end-to-end compiler orchestration, CLI execution and transactional output writing.
- [`porting/batches/012.md`](porting/batches/012.md) — native egui compiler screen, background execution, cancellation and diagnostics.
- [`porting/batches/013.md`](porting/batches/013.md) — recovery foundations, enum resolution, canonical source writing and blob comparison.
- [`porting/batches/014.md`](porting/batches/014.md) — prefix-bytecode expression decompilation.
- [`porting/batches/015.md`](porting/batches/015.md) — structured statement and control-flow decompilation.
- [`porting/batches/016.md`](porting/batches/016.md) — deterministic source-document export and conservative `.rsblob` recovery orchestration.
- [`porting/batches/017.md`](porting/batches/017.md) — declaration-aware control-flow comparison and canonical graph normalization.
- [`porting/batches/018.md`](porting/batches/018.md) — round-trip-verified compiled method-body comparison.
- [`porting/batches/019.md`](porting/batches/019.md) — persistent comparison artifacts, compiler-reference discovery and comparison-file contracts.
- [`porting/batches/020.md`](porting/batches/020.md) — merge-plan contracts, declaration identities, wrapper-selection closure and safe cached-plan composition.
- [`porting/batches/021.md`](porting/batches/021.md) — RTTI-backed declaration dependency analysis and complete dependency-scope graph construction.
- [`porting/batches/022.md`](porting/batches/022.md) — executable merge-plan construction, class/member conflicts, manual choices, related loose files and compile-dependency closure.

Run the native UI with `cargo run -p smr-app` after installing the stable Rust
toolchain. The standalone compiler is available as `cargo run -p wscompiler-cli
--bin wscompiler -- --help`. The egui compiler screen is connected to the shared compiler service; other unported workflows remain read-only.


## Native compiler screen (Batch 012)

The egui application now exposes a WitcherScript compiler workflow. Enter the project and vanilla scripts directories, optionally add reference paths (one per line) and an RTTI file, then use **Compile to .rsblob** or **Check only**. Compilation runs on a worker thread, supports cooperative cancellation, and displays structured compiler diagnostics. Compile output is committed through the CLI crate's transactional writer with overwrite protection. Paths are currently pasted/entered manually; native browse dialogs and detailed phase progress are not yet implemented.

## Recovery progress (Batch 016)

The recovery layer now includes the full `Decompiler.cs` method surface, deterministic `ScriptWriter.cs` document export and `BlobDecompiler.Recover` orchestration. Recovery validates literals and control flow, preserves unsupported-content issues, attaches defaults that require compiled metadata, and restores annotation function flags. `ControlFlowComparison.cs` now has a Rust counterpart from Batch 017; runtime testing and C# differential validation remain pending; see [`PORT_STATUS.md`](PORT_STATUS.md) for the exact boundary.


## Blob merge engine foundations (Batches 019–022)

The engine now has a persistent SHA-256-verified GZip cache for validated method-body comparison artifacts, a resolver for active `.rsblob` and declaration-only compiler references, and path/label contracts for source comparison files. Batch 020 adds merge-plan contracts, declaration keys, wrapper-selection helpers and safe composition of independent cached plans. Batch 021 adds RTTI-backed declaration/provider lookup, inherited member resolution and dependency-scope graph construction. Batch 022 adds an executable `MergePlanner::create` path with selected and related loose-file selection, class/enum/member merging, conflict options and manual choices, wrapper ordering, output layout, typed implicit-enum-renumbering errors, external compiled-provider edges, compile closure, recursive loose-caller inclusion to a fixed point, typed retained-default comparison and compiler-reference discovery. Full preflight, persistent execution-plan validation, conflict adoption and transactional merge execution remain incomplete, so the blob-merge page remains read-only.
