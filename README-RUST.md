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
- [`porting/batches/033.md`](porting/batches/033.md) — first executable C# differential-validation harness.
- [`porting/batches/034.md`](porting/batches/034.md) — compiled-blob dependency analysis and provider-grouped diagnostics.
- [`porting/batches/035.md`](porting/batches/035.md) — shared script-symbol key generation and semantic flag contracts.
- [`porting/batches/036.md`](porting/batches/036.md) — scoped field/default members and typed conflict fingerprints.
- [`porting/batches/037.md`](porting/batches/037.md) — scoped member type resolution across mods and inherited classes.
- [`porting/batches/038.md`](porting/batches/038.md) — persistent compiled-script symbol cache with source/parser identity, dependency metadata and integrity checks.
- [`porting/batches/039.md`](porting/batches/039.md) — fast `.rsblob` semantic-symbol and dependency extraction with cache integration.
- [`porting/batches/040.md`](porting/batches/040.md) — token-based loose WitcherScript symbol/member scanning, annotation classification and vanilla-equivalence fingerprints.
- [`porting/batches/041.md`](porting/batches/041.md) — loose-script and compiled-blob input selection with `content/precompiled.rsblob` suppression.
- [`porting/batches/042.md`](porting/batches/042.md) — load-order-aware compiled body and wrapper conflict analysis.
- [`porting/batches/043.md`](porting/batches/043.md) — compiled enum numeric-collision detection and reporting.
- [`porting/batches/044.md`](porting/batches/044.md) — file-index category metadata and localization fallbacks.
- [`porting/batches/045.md`](porting/batches/045.md) — initial ModFile path classification and mod-name extraction.
- [`porting/batches/046.md`](porting/batches/046.md) — ModFile category selection, bundle ownership and source/vanilla path resolution.
- [`porting/batches/047.md`](porting/batches/047.md) — load-order-aware ModFile conflict aggregation and display-source selection.
- [`porting/batches/048.md`](porting/batches/048.md) — precompiled conflict reports for scoped members, blocked wrappers and competing compiled definitions.
- [`porting/batches/049.md`](porting/batches/049.md) — XML equipment-variant category and rule-interaction analysis.
- [`porting/batches/050.md`](porting/batches/050.md) — XML item definition-order diagnostics and load-order warnings.
- [`porting/batches/051.md`](porting/batches/051.md) — general XML override winner policy, external-source uncertainty and pairwise equipment-variant load-order resolution.
- [`porting/batches/052.md`](porting/batches/052.md) — XML override resource parsing, parameter/tag canonicalization and equipment-rule extraction.
- [`porting/batches/053.md`](porting/batches/053.md) — per-mod XML declaration aggregation and equipment-variant section semantics.
- [`porting/batches/054.md`](porting/batches/054.md) — cross-mod XML override conflict rows and item/equipment-variant competition analysis.
- [`porting/batches/055.md`](porting/batches/055.md) — XML conflict tooltips, variant-pair priority explanations and general XML winner diagnostics.
- [`porting/batches/056.md`](porting/batches/056.md) — POTATO70 bundle index parsing and bounded zlib/LZ4 resource extraction.
- [`porting/batches/057.md`](porting/batches/057.md) — schema-4 bundle listing cache and bounded parallel bundle scan coordination.
- [`porting/batches/058.md`](porting/batches/058.md) — isolated tool-job context, process contracts and native bundle-resource adapter.
- [`porting/batches/059.md`](porting/batches/059.md) — native process execution, concurrent output streams, progress, timeout/cancellation and process-tree termination.
- [`porting/batches/060.md`](porting/batches/060.md) — Mod.io installed-package discovery, repeated configuration entries and atomic priority reordering.
- [`porting/batches/061.md`](porting/batches/061.md) — ModFileIndex scan core: source discovery, scan planning, bundle coordination and indexed file registration.
- [`porting/batches/062.md`](porting/batches/062.md) — vanilla item XML catalog and the index XML comparison phases.
- [`porting/batches/063.md`](porting/batches/063.md) — semantic index phases: symbol reading, dependency baseline and scoped-member resolution.
- [`porting/batches/064.md`](porting/batches/064.md) — blob merge storage, recovered-script exports and blob source discovery.
- [`porting/batches/065.md`](porting/batches/065.md) — transaction state plumbing: inventory-embedded state, validation and inspection.
- [`porting/batches/066.md`](porting/batches/066.md) — transaction apply, restore and interrupted-merge recovery.
- [`porting/batches/067.md`](porting/batches/067.md) — merge replacement journal, `Replace` and `RecoverUpdate`.
- [`porting/batches/068.md`](porting/batches/068.md) — disabled-script recovery scan, validation log and loaded merge record.
- [`porting/batches/069.md`](porting/batches/069.md) — merge recipe history (`recipe.json`) with decision and ownership persistence.
- [`porting/batches/070.md`](porting/batches/070.md) — compiled-output placement and removal grouping.
- [`porting/batches/071.md`](porting/batches/071.md) — merge inventory updates and workspace snapshot verification.
- [`porting/batches/072.md`](porting/batches/072.md) — canonical load-order model and runtime comparison.
- [`porting/batches/073.md`](porting/batches/073.md) — ignored-conflict persistence with fingerprints and permanent rules.
- [`porting/batches/074.md`](porting/batches/074.md) — FileIndex data-model bookkeeping for the earlier WIP port.
- [`porting/batches/075.md`](porting/batches/075.md) — the workspace load pipeline and the artifact cache.
- [`porting/batches/076.md`](porting/batches/076.md) — merge-output validation with game-rejected loose syntax checks.
- [`porting/batches/077.md`](porting/batches/077.md) — check-cache helper fingerprints and plan dependencies.
- [`porting/batches/078.md`](porting/batches/078.md) — loaded-state minimal selection planning with wrapper recovery.
- [`porting/batches/079.md`](porting/batches/079.md) — inventory merge outputs, rename detection and conflict resolution.
- [`porting/batches/080.md`](porting/batches/080.md) — conflict search, prepared-conflict filtering and scan-cache clearing.
- [`porting/batches/081.md`](porting/batches/081.md) — merge session state and the workflow host contracts.
- [`porting/batches/082.md`](porting/batches/082.md) — merge selection rows and merge progress reporting.
- [`porting/batches/083.md`](porting/batches/083.md) — blob-merge build orchestration with the compilation key.
- [`porting/batches/084.md`](porting/batches/084.md) — saved-plan reuse, component composition and body-comparison re-planning.
- [`porting/batches/085.md`](porting/batches/085.md) — the blob-merge workflow run from decisions through installation.
- [`porting/batches/086.md`](porting/batches/086.md) — blob-merge removal with restore and partial rebuild orchestration.
- [`porting/batches/087.md`](porting/batches/087.md) — merge deletion with blocked-bundle handling and repack requests.
- [`porting/batches/088.md`](porting/batches/088.md) — script merge service and mod folder rename service.
- [`porting/batches/089.md`](porting/batches/089.md) — blob-merge preflight scan orchestrator with reuse, refresh and persisted scopes.
- [`porting/batches/090.md`](porting/batches/090.md) — merge reconciler passes and unregistered-output removal.
- [`porting/batches/091.md`](porting/batches/091.md) — ordinary text-file merge and bundle repacking.
- [`porting/batches/092.md`](porting/batches/092.md) — XML coverage analysis with keyed child matching.
- [`porting/batches/093.md`](porting/batches/093.md) — bundled XML existing-merge verification.
- [`porting/batches/094.md`](porting/batches/094.md) — bundled XML merge adoption with saved-state checks.
- [`porting/batches/095.md`](porting/batches/095.md) — localization core with language packs and CSV templates.
- [`porting/batches/096.md`](porting/batches/096.md) — vanilla bundle index with sampled fingerprints and cached listings.
- [`porting/batches/097.md`](porting/batches/097.md) — CSV merge inputs with table alignment and conflict rows.
- [`porting/batches/098.md`](porting/batches/098.md) — ModFileIndex merge-check preparation with the semantic preflight scan.
- [`porting/batches/099.md`](porting/batches/099.md) — Inspector launch snapshot and context with revision hashing.
- [`porting/batches/100.md`](porting/batches/100.md) — priority trade-off tooltips over bundle assets and blob wrappers.
- [`porting/batches/101.md`](porting/batches/101.md) — KDiff3 merge-tool run and the game launcher with Steam detection.
- [`porting/batches/102.md`](porting/batches/102.md) — W3Bundle/wcc_lite packer wrapper with migration, validation and terms consent.
- [`porting/batches/103.md`](porting/batches/103.md) — application update pipeline with release selection, weekly checker and Nexus parsing.
- [`porting/batches/104.md`](porting/batches/104.md) — keyboard shortcuts with validation and the live-text binding registry.
- [`porting/batches/105.md`](porting/batches/105.md) — portable settings with embedded defaults and legacy import.
- [`porting/batches/106.md`](porting/batches/106.md) — application path helpers and the Inspector launch flow.
- [`porting/batches/107.md`](porting/batches/107.md) — CustomLoadOrder conflict queries, Mod.io appending and mods.settings persistence.
- [`porting/batches/108.md`](porting/batches/108.md) — transaction-aware vanilla-baseline compaction on inventory saves.
- [`porting/batches/109.md`](porting/batches/109.md) — GameXmlReader repeated-`stackable` recovery orchestration.
- [`porting/batches/110.md`](porting/batches/110.md) — PrecompiledConflictReport UiText catalog localization.
- [`porting/batches/111.md`](porting/batches/111.md) — Mods and load order screen wired to the engine (settings, scan, mods.settings editing).
- [`porting/batches/112.md`](porting/batches/112.md) — Conflict analysis screen wired to the shared scan state with search and per-file details.
- [`porting/batches/113.md`](porting/batches/113.md) — Tools and recovery screen wired to the game launcher and wcc_lite validation.
- [`porting/batches/114.md`](porting/batches/114.md) — Settings screen wired to the portable AppSettings editor.
- [`porting/batches/115.md`](porting/batches/115.md) — Blob merges readiness screen over the preflight scan.
- [`porting/batches/116.md`](porting/batches/116.md) — Blob-merge execution flow with KDiff3 text merges wired into the shell.
- [`porting/batches/117.md`](porting/batches/117.md) — Localization activation with the UiLanguage setting and live pack switching.
- [`porting/batches/118.md`](porting/batches/118.md) — REDkit compiler differential validation: three installed mods and the full 1524-file vanilla tree compile byte-identically.
- [`porting/batches/119.md`](porting/batches/119.md) — Keyboard shortcut editor over the portable settings with capture, validation and rollback.
- [`porting/batches/120.md`](porting/batches/120.md) — Appearance settings with live egui theme switching.
- [`porting/batches/121.md`](porting/batches/121.md) — live end-to-end validation: SourceDirectory fix, settings-path wiring and the sandbox merge run.
- [`porting/batches/122.md`](porting/batches/122.md) — decompiler differential corpus: all 21 installed mod blobs recover byte-identically.
- [`porting/batches/123.md`](porting/batches/123.md) — diagnostic ordering fix (W001 before C005) and the shared decompiler defect behind the C005 merge abort.
- [`porting/batches/124.md`](porting/batches/124.md) — full differential sweep: 84 passing checks including the 1,524-file tree.
- [`porting/batches/125.md`](porting/batches/125.md) — the shell reports the finished port (validated banner, refreshed subsystem status).
- [`porting/batches/126.md`](porting/batches/126.md) — warning-free build: deprecated XML decoding migrated, dead code removed.
- [`porting/batches/127.md`](porting/batches/127.md) — clippy-clean workspace and a Windows-only separator fix in the replaceable-output check.
- [`porting/batches/128.md`](porting/batches/128.md) — post-lint full sweep: 84 passing checks confirm the cleanups changed nothing.
- [`porting/batches/129.md`](porting/batches/129.md) — Rust-only repository: C# reference and snapshots untracked and purged from the published history.
- [`porting/batches/118.md`](porting/batches/118.md) — REDkit compiler differential validation: three installed mods and the full 1,524-file vanilla tree compile byte-identically.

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


## Compiled-blob dependency analysis (Batch 034)

`blob_dependency_analysis.rs` ports `BlobDependencyAnalyzer.Analyze` and `BlobDependencyReport.Format` over scanner-provided blob metadata, semantic symbols, loose-source availability and load-order settings. It preserves conservative handling of unknown/disabled states, duplicate settings (first entry wins with a warning), ambiguous duplicate providers, external/mod.io eligibility, runtime-group ordering, inherited function-name availability and class/type/function report classification. The Rust API returns duplicate-setting warnings alongside dependency issues and formats provider-grouped English fallback diagnostics. It does not parse `.rsblob` files, discover symbols, read load-order files or scan the filesystem; those remain responsibilities of the future file-index adapter. Sixteen regression tests are authored. Cargo and C# differential validation remain pending.


## Shared script-symbol contracts (Batch 035)

`crates/smr-engine/src/script_symbols.rs` is the shared implementation of the C# `ScriptSymbolKey` and `ScriptSymbolKind` contracts. It owns the canonical component escaping and validation, function-scope normalization, exact bit assignments and conflict-priority masks. Blob dependency analysis keeps its existing `BlobScriptSymbolKind` public name as an alias, while blob merge planning and symbol-output preflight call the same key builder. The file-index readers, symbol cache and live scanner are still not ported.


## Scoped script members (Batch 036)

`crates/smr-engine/src/scoped_script_member.rs` ports `ScopedScriptMember.cs` using the existing compiler AST and default-value converter. It creates one comparable record per non-import field and per binary/source default, preserves state-machine ownership and compiler flags, flattens fully keyed nested defaults, and retains mixed/unkeyed compound values as JSON. Fingerprints normalize field types, inherited default types, integer/float/Boolean values and typed array nodes; compound JSON uses System.Text.Json-compatible BasicLatin escaping. The module is a reusable projection only: `ModFileIndex`, loose/compiled symbol discovery, symbol cache persistence and filesystem scanning remain unported. Seventeen regression tests are authored. Cargo and C# differential validation remain pending.


## Scoped member type resolution (Batch 037)

`crates/smr-engine/src/scoped_member_type_resolution.rs` ports the type-resolution algorithm from `ModFileIndex.ScopedMembers.cs` as an explicit-input function. It resolves a default member from its own mod, the indexed scoped-field map, a unique cross-mod field type, or an unambiguous inherited field. Parent facts are merged from compiled and loose dependency metadata plus the scoped-parent map; conflicts are rejected and inheritance cycles terminate. The function does not own the live `ModFileIndex` state or scan files; those remain integration work. Thirteen regression tests are authored. Cargo and C# differential validation remain pending.


## External tool foundations (Batch 058)

The engine now has a job-owned directory context for tool temp/home/AppData/Java preferences, environment-variable isolation and guarded output paths. Process invocation contracts keep arguments separate from shell quoting and preserve output/result semantics. The native bundle-resource adapter uses the existing POTATO70 reader and rejects extraction roots outside the job directory. The process runner and vanilla bundle index are still separate, unported components.


## Native process execution (Batch 059)

`crates/smr-engine/src/process_runner.rs` exposes an injectable `ProcessRunnerService` and runs external tools without shell-string argument construction. `CancellationToken` is re-exported from `smr-engine` for both compiler and process cancellation. It drains stdout and stderr concurrently, decodes UTF-8 with replacement behavior, reports line progress, applies environment overrides/removals, resolves working directories and supports caller cancellation and request timeouts. Unix launches use a dedicated process group to terminate ordinary descendants that inherit it; Windows uses `taskkill /T /F` with parent-process fallback. A descendant that deliberately detaches into another session is outside the Unix process-group mechanism. Timeout/cancellation errors retain the observed exit code and partial output. The implementation is synchronous and uses worker threads for pipe draining. Runtime and C# differential checks remain pending.
