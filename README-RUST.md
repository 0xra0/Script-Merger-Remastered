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
- [`porting/batches/023.md`](porting/batches/023.md) — verified candidate generation, cached compilation reuse, manifest creation and post-write default validation.
- [`porting/batches/024.md`](porting/batches/024.md) — persistent vanilla baseline cache, input compaction and installed-file revalidation.
- [`porting/batches/025.md`](porting/batches/025.md) — persistent saved execution plans and dependency-aware cache invalidation.
- [`porting/batches/026.md`](porting/batches/026.md) — persistent blob-merge readiness results and per-selection cache filtering.
- [`porting/batches/027.md`](porting/batches/027.md) — read-only inventory XML projection and safe discovery of unregistered managed outputs.
- [`porting/batches/028.md`](porting/batches/028.md) — XmlSerializer-compatible inventory writing, opaque BlobMergeState preservation, recoverable save and legacy xxHash32 source-hash backfill.
- [`porting/batches/029.md`](porting/batches/029.md) — moved-source folder resolution and non-mutating blob-merge lifecycle change detection.
- [`porting/batches/030.md`](porting/batches/030.md) — safe adoption of recorded ordinary script merges into blob-merge plans.
- [`porting/batches/031.md`](porting/batches/031.md) — resolved-selection preflight checks and complete symbol-output indexing.
- [`porting/batches/032.md`](porting/batches/032.md) — blob conflict selection and fixed-point linked conflict grouping.

Run the native UI with `cargo run -p smr-app` after installing the stable Rust
toolchain. The standalone compiler is available as `cargo run -p wscompiler-cli
--bin wscompiler -- --help`. The egui compiler screen is connected to the shared compiler service; other unported workflows remain read-only.


## Native compiler screen (Batch 012)

The egui application now exposes a WitcherScript compiler workflow. Enter the project and vanilla scripts directories, optionally add reference paths (one per line) and an RTTI file, then use **Compile to .rsblob** or **Check only**. Compilation runs on a worker thread, supports cooperative cancellation, and displays structured compiler diagnostics. Compile output is committed through the CLI crate's transactional writer with overwrite protection. Paths are currently pasted/entered manually; native browse dialogs and detailed phase progress are not yet implemented.

## Recovery progress (Batch 016)

The recovery layer now includes the full `Decompiler.cs` method surface, deterministic `ScriptWriter.cs` document export and `BlobDecompiler.Recover` orchestration. Recovery validates literals and control flow, preserves unsupported-content issues, attaches defaults that require compiled metadata, and restores annotation function flags. `ControlFlowComparison.cs` now has a Rust counterpart from Batch 017; runtime testing and C# differential validation remain pending; see [`PORT_STATUS.md`](PORT_STATUS.md) for the exact boundary.


## Blob merge engine foundations (Batches 019–026)

The engine now has a persistent SHA-256-verified GZip cache for validated method-body comparison artifacts, a resolver for active `.rsblob` and declaration-only compiler references, and path/label contracts for source comparison files. Batch 020 adds merge-plan contracts, declaration keys, wrapper-selection helpers and safe composition of independent cached plans. Batch 021 adds RTTI-backed declaration/provider lookup, inherited member resolution and dependency-scope graph construction. Batch 022 adds an executable `MergePlanner::create` path with selected and related loose-file selection, class/enum/member merging, conflict options and manual choices, wrapper ordering, output layout, typed implicit-enum-renumbering errors, external compiled-provider edges, compile closure, recursive loose-caller inclusion to a fixed point, typed retained-default comparison and compiler-reference discovery. Batch 023 adds verified candidate generation, cached `.rsblob` reuse, compiler invocation, input revalidation, output hashing, schema-4 manifest creation and post-write source/compiled default checks. Batch 024 completes the vanilla baseline cache lifecycle with bounded PascalCase JSON cache reads using the default .NET escaping rules, recoverable temporary-file writes, input compaction and recursive installed-file revalidation against the stored SHA-256 fingerprint. Batch 025 adds serializable saved plans, a bounded SHA-256/GZip plan cache, global-input/settings/scoped-inventory/source/output validation and changed-source relevance checks. The validation context is not yet connected to a complete live scan. Live scanner integration for readiness-cache filtering, merge preflight, conflict adoption and transactional merge execution remain incomplete, so the blob-merge page remains read-only.


Batch 026 adds a Rust-specific persistent readiness cache for blob-merge scans. It validates global input and inventory state, then filters individual selection results by settings, dependency-scoped inventory, source snapshots, output presence and inspected changes in unselected sources. The live `LoadedBlobMerge` scanner still needs to provide these observations; cache reuse is not yet wired into a full merge workflow.

Batch 027 adds a read-only parser for the original `MergeInventory.xml`,
definite path-absence checks and safe discovery of unregistered outputs under
validated managed mod folders. It preserves malformed inventory errors,
excludes paths already owned by inventory records, and skips linked descendants.
It does not yet write inventory XML or remove outputs.


## Merge inventory persistence (Batch 028)

The inventory projection now writes the C# XmlSerializer element/attribute
shape, preserves the opaque `BlobMergeState` subtree and root namespace
declarations, tracks script/XML/bundle collection changes, and provides a
path-bound `MergeInventoryStore` with read-error preservation, temporary-file
replacement, backup restoration and missing-source-hash backfill. Inventory
`IncludedMod.Hash` values use the original seed-zero xxHash32 algorithm and
uppercase unpadded hexadecimal formatting; SHA-256 remains reserved for
manifests and persistent cache integrity. Transaction-aware vanilla-baseline
compaction and conflict-resolution semantics are still pending.


## Blob-merge lifecycle foundations (Batch 029)

The engine can now locate moved source folders by comparing every recorded script
input hash, reject ambiguous matches, validate moved-folder journal mappings and
remap manifest paths. It also classifies missing, disabled, renamed and changed
sources plus missing merged outputs, and produces case-insensitive removal
scopes. This lifecycle layer is read-only: transaction-state loading, journal
recovery, live scanner integration, conflict adoption and transactional writes
remain pending.


## Ordinary-merge adoption (Batch 030)

The engine can now adopt an ordinary loose-script merge into a blob-merge plan
only when the existing output has an unambiguous `MergeInventory.xml` ownership
record. It captures the output's current SHA-256 as a guard, preserves the
ordinary merge record for restoration, maps temporary loose-output ownership
back to the original contributing mods by path or declaration identity, and
combines prior/adopted replaceable-output hashes. The adoption API takes a
focused view of `LoadedBlobMerge`; it is not the live scanner or complete merge
workflow. Unregistered and ambiguous outputs fail closed. Runtime and C#
differential validation remain pending.


## Blob-merge preflight foundations (Batch 031)

The engine now has a focused readiness evaluator for a resolved merge plan. It applies load-order, source-kind, recovery and inventory failure checks; verifies managed loose-output paths; permits replacement only for prior blob outputs or inventory-owned ordinary merges; records compiled placement presence; and blocks rebuilding when a previously generated compiled blob was edited. `symbol_outputs` maps class/type, state-machine, field, nested-default, method/function and enum symbols to planned output files using the C# symbol-key escaping rules. This is not yet the full `BlobMergePreflight.Scan` implementation: the live file index, `LoadedBlobMerge` loader, connected-source recovery, linked conflict groups and persisted scope-aware cache orchestration remain pending.


## Conflict selection and linked groups (Batch 032)

`blob_conflict_selection.rs` ports the source-selection rules over an explicit, UI-independent `BlobConflictFile` projection. It requires an ordinary non-Mod.IO conflict backed by `content/precompiled.rsblob`, prefers priority-conflict blob definitions, checks that a multi-file selection belongs to one scan, expands linked groups before combined inspection, and preserves unselected sources only when readiness proves they are unchanged. The pair-selection fallback accepts the dependency closure from the scanner rather than implementing its own load-order graph.

`LinkedBlobMergeGroup` repeatedly joins conflicts that share compiled blob inputs, loose source files or output paths and re-inspects the combined selection until no more groups join. It also provides stable selection/layout keys, symbol-specific output mapping, vanilla-script-relative display paths (including DLC `content/scripts` fallback), labels and wildcard path matching. The model is not the live file index: scanner integration, C# differential tests and Cargo validation remain pending.
