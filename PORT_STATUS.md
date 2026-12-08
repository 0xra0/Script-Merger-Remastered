# Rust port status

**Current batch:** 129 — Rust-only repository
**Branch:** `master`
**Source baseline:** uploaded Script Merger Remastered archive
**Status:** the WitcherScript compiler has a source-level end-to-end Rust path through parsing, semantic validation, code generation, `.rsblob` assembly, compile/check CLI execution and a native egui compile/check screen. Recovery includes enum resolution, canonical AST writing, normalized blob comparison, method-level bytecode decompilation, deterministic document export and conservative blob recovery. The engine includes round-trip-verified method-body comparison, persistent compressed comparison artifacts, compiler-reference discovery, merge-plan contracts, declaration/member planning, wrapper ordering, candidate generation, input/output hashing, vanilla-baseline persistence, saved-plan persistence and a separate readiness-result cache. Batch 027 adds a read-only projection of the original `MergeInventory.xml`, preserves inventory read errors, ports definite path-absence checks and discovers unregistered outputs only inside validated managed mod roots while skipping filesystem links. Batch 028 adds XmlSerializer-shaped inventory output, preservation of the opaque `BlobMergeState` subtree, collection-category change flags, `MergeInventoryStore` read/save/hash-backfill behavior, recoverable temporary/backup replacement and the original C# xxHash32 source hash. Inventory conflict resolution, transaction-aware vanilla-baseline compaction, live `LoadedBlobMerge` scanner wiring, full preflight orchestration, conflict-choice execution and transactional execution remain incomplete. Further compiler, recovery and engine differential validation remains incomplete. FileIndex now has compiled/loose symbol readers and cache, compiled body/wrapper and enum conflict analysis, shared category metadata, ModFile path classification and resolution, load-order-aware conflict aggregation, precompiled conflict reports, and a growing XML override pipeline. Batches 049–054 add equipment-variant interaction rules, XML definition-order diagnostics, shared XML winner policy, resource parsing, per-mod declaration aggregation and cross-mod whole-definition/parameter/variant conflict rows. Batch 055 adds the XML tooltip descriptions, variant-pair priority explanations, general XML winner explanations and caller-supplied localization projection. Batches 056–059 add POTATO70 bundle indexing and resource extraction, the bundle listing cache, parallel scan coordination, tool-job isolation, bundle-resource contracts and the native process runner. Batch 060 adds Mod.io installed-package discovery from state.json, repeated `mod` configuration entries and atomic priority reordering plus the game-settings folder resolution. Batch 056 ports POTATO70 index validation for both 304-byte and 320-byte records, path normalization, raw/zlib/LZ4 payload decoding, multi-resource reads and safe extraction with the original 512 MiB limit. Batch 057 adds the schema-4 bundle listing cache, native header/table fingerprints with full-file fallback, external-tool fingerprinting, cache integrity checks, best-effort atomic persistence and bounded parallel scan coordination with stable result ordering. Batch 058 adds isolated tool-job directories and environment overrides, case-insensitive process request/result contracts, bundle-resource interfaces, cancellation checks and the native RemasteredBundleResourceTool adapter. Batch 059 adds native ProcessRunner execution with concurrent stdout/stderr draining, UTF-8 replacement decoding, line progress callbacks, independent argument passing, working-directory and environment handling, process-tree termination, caller cancellation, timeout handling and partial-output preservation. The XML subsystem remains partial: full .NET NFKC and legacy-encoding compatibility, live ModFileIndex integration and end-to-end mod-directory scanning remain pending. Batch 096 adds the vanilla bundle index: sampled-content fingerprints over cached bundle listings, group discovery reuse, entry refresh through the bundle-resource tool and the vanilla locator wiring for bundled XML verification. Bundle, tooltip and process lifecycle runtime parity remain unverified.

Batch 056 ports `PotatoBundleIndexReader` and the file-oriented `RemasteredBundleFile` operations into `bundle_file.rs`. It detects and validates both unmarked 304-byte/64-bit-offset and 320-byte/32-bit-offset POTATO70 records, strictly decodes UTF-8 resource names, rejects duplicate/unsafe paths and invalid payload ranges, and preserves record metadata. It adds ordered path listing, index-ordered selective resource reads, extraction under a checked output root, raw payload handling, zlib codec 1 and raw LZ4 codecs 4/5, and connects `XmlOverrideConflictAnalyzer.ReadBundle` selection to the existing XML parser through strict and best-effort Rust APIs, including extended lengths and overlapping match copies. The original 512 MiB packed/unpacked resource cap is enforced. Twenty-one Rust regression tests cover both layouts, metadata, malformed tables/names/ranges, path traversal, filtering/order, zlib, LZ4 and extraction. The C#/Rust `remastered-bundle` differential mode uses shared deterministic fixtures for both layouts and all three compressed codecs. Static verification passes; Cargo formatting/build/runtime tests and .NET differential execution remain unrun because the authoring environment has neither Rust nor .NET toolchains. The async `IBundleResourceTool`/`ToolJobContext` adapter, `VanillaBundleIndex` and live `ModFileIndex` integration remain pending; the reusable listing cache and parallel scanner are ported in Batch 057.


Batch 057 ports `BundleListingCache` and `BundleScanCoordinator` into `bundle_scan.rs`. Cache schema 4 is preserved with PascalCase JSON, the native POTATO70 identity hashes the 32-byte header plus resource table, non-POTATO inputs use a full-file SHA-256, and optional executable/companion fingerprints invalidate external listing-tool results. Cache entries validate bundle length, bundle/tool fingerprints, non-empty paths and the exact ordered path-list hash. Writes use a flushed temporary file and recoverable replacement; cache read/write failures remain non-fatal. The coordinator uses a bounded worker pool, checks that requested bundles still exist, shares cache entries, invokes progress from worker threads and returns results in original request order. Eight Rust regression tests cover native/fallback caching, corruption recovery, identity changes, stable scan ordering, progress and missing-bundle/worker-count failures. The C#/Rust `bundle-listing-cache` differential mode checks cache JSON interoperability in both directions for native and fallback listing paths. Static verification is authored; Rust and .NET runtime/differential execution remain unrun because the environment has neither toolchain. `ToolJobContext`, resource-tool contracts/adapter, `VanillaBundleIndex` and live `ModFileIndex` integration remain pending.

Batch 051 ports the XML-specific policy methods from `LoadOrder/CustomLoadOrder.cs` into `xml_override_policy.rs`, including enabled-source validation, ordinary XML runtime winners, item default/extend policy outcomes, vanilla/default retention, disabled-default detection, external Mod.io uncertainty, pairwise equipment-rule comparisons, effective item-list selection, `item_extension` precedence and XML source ordering. It also ports the `XmlOverrideResolution.cs` outcome/result contracts. `CustomLoadOrder.cs` remains a partial port: settings parsing/persistence, watcher lifecycle, Mod.io discovery, general load-order operations and precompiled winner resolution remain outstanding. Twenty-seven Rust regression tests and a C#/Rust `xml-override-policy` differential mode are authored. Static verification passes; Cargo and .NET runtime validation remain pending because those toolchains are unavailable in the authoring environment.


Batch 052 adds `xml_override_reader.rs`, a resource-level port of `XmlOverrideConflictAnalyzer.ReadXml`, `ReadResources`, `GetMountedDlcName`, parameter/tag normalization, element canonicalization and equipment-variant extraction. It accepts UTF-8 and BOM-marked or signature-detected UTF-16, recognizes the `UTF8-BOM` alias only with a UTF-8 BOM, prohibits DTDs, applies the 64 Mi-character document limit and tolerates repeated `stackable` attributes only at the exact `redxml/definitions/items/item` path while retaining the first value. The reader emits the existing XML definition/parameter/equipment models, preserves resource metadata and declaration order, and offers strict and best-effort multi-resource APIs. Twenty-nine Rust regression tests and a C#/Rust `xml-override-reader` differential mode are authored. The normalization helper currently implements whitespace collapsing plus a documented compatibility subset, not the complete .NET FormKC/NFKC algorithm; legacy code pages, exact .NET parser diagnostics, bundle extraction, cross-mod conflict analysis and live `ModFileIndex` integration remain pending. Static verification passes; Cargo and .NET runtime validation remain pending because those toolchains are unavailable in the authoring environment.

Batch 053 adds `xml_override_aggregation.rs`, a source-level port of `XmlOverrideConflictAnalyzer.AggregateSource` plus the source-mod grouping stage used by `Analyze` and `AnalyzeVariants`. It preserves later-declaration parameter overwrite behavior, first-seen dictionary key order, first source metadata, case-insensitive resource/policy de-duplication, `replace` detection, declaration counts, exact-case variant-type agreement, nullable declaration-order sorting, same-resource gating and the distinct `item_extension` additive versus `item` replacement/clearing rules. Twenty-four Rust regression tests cover empty groups, overwrite order, resource and mode de-duplication, mixed definition types, known/unknown section ordering, empty lists, item-extension accumulation and item-list replacement. The C#/Rust `xml-override-aggregation` differential mode projects aggregated sources from the original analyzer and compares them with the Rust helper. Cross-mod conflict row construction, full `AnalyzeVariants`, bundle extraction, tooltips and live `ModFileIndex` integration remain pending. Static verification is provided by `scripts/verify-batch-053.py`; Cargo and .NET runtime/differential execution remain unrun because the authoring environment has no Rust or .NET toolchain.

Batch 033 adds the first executable C# differential validation. `scripts/verify-diff-csharp.sh` builds both implementations on Linux (.NET 8 targets run on the installed SDK via roll-forward) and compares: compiler `compile`/`check` JSON results and byte-identical `.rsblob` output over valid, complex and broken corpora (including CRLF, UTF-8 BOM, UTF-16 LE and non-ASCII inputs); `MergeInventorySnapshot::to_xml` against `XmlSerializer` output byte-for-byte (the writer was reworked to emit the declaration, two-space indentation, `<X />` empty elements, xsi/xsd-only root namespaces and a re-indented BlobMergeState subtree, all confirmed against the C# reference); `find_unregistered_merge_outputs` against `UnregisteredMergeOutputs.Find`; and vanilla-baseline fingerprints against `VanillaBaselineStore.Describe`. All eleven checks pass. The harness lives in `scripts/diff-csharp-harness/` with a `crates/smr-engine/examples/diff_harness.rs` counterpart. Fixing the author-time test defects also made four previously failing unit tests pass: inventory XML writer shape, preflight cache-key case folding, adoption inventory helper serialization and vanilla-baseline compaction preconditions.

Batch 024 completes the `VanillaBaselineStore` cache lifecycle: deterministic PascalCase JSON entries, bounded cache reads, temporary-file writes with rename-based replacement, recoverable cache failures, compaction of vanilla `.ws` input hashes, recursive installed-file discovery, and re-hashing before a baseline is accepted. A missing or corrupt cache is rebuilt only when the current filesystem still matches the stored fingerprint. The API remains comparison-only and does not authorize writes to vanilla files. Nine regression tests are authored; Cargo and C# differential validation must be run on the user's development machine.

Batch 025 adds the persistent `SavedExecutionPlan` record and Rust-specific plan artifact store. Reuse now has explicit validation for global input hashes, selected settings, scoped inventory, dependency-scope sources, output presence and inspected changes in unselected sources. Changed sources that cannot be inspected and sources with unknown Mod.IO state invalidate the cache. Sixteen regression tests are authored. Batch 026 adds the separate blob-merge readiness cache contract and selection filtering. Twelve regression tests are authored. Both caches still need live scanner integration and C# differential validation.

Batch 027 ports a read-only inventory projection and the non-destructive discovery path from `Inventory/MergeInventory.cs`, `Inventory/MergeInventoryStore.cs`, `Inventory/PathAbsence.cs` and `Inventory/UnregisteredMergeOutputs.cs`. It parses the C# XmlSerializer-shaped inventory records, preserves malformed/unreadable inventory errors, exposes source-reference lookup/rename operations, confirms absence only on definite not-found errors, and scans only configured/known managed mod roots for unregistered `.ws`, `.xml`, `.bundle`, `.rsblob` and `metadata.store` outputs. The scanner refuses traversal paths, rejects linked managed roots and skips linked descendants. The XML writer, hash backfill, conflict-resolution logic and destructive `UnregisteredMergeOutputs.Remove` transaction are not ported. Fifteen regression tests are authored. A duplicate `blob_merge_check_cache` module/export declaration in the Batch 026 snapshot is also removed. Rust compilation and C# differential validation remain pending in this authoring environment.
Batch 028 extends the inventory projection into a persistence layer. `MergeInventorySnapshot::to_xml` writes the C# XmlSerializer element order and IncludedMod attributes, preserves root namespace declarations and carries the opaque `BlobMergeState` subtree unchanged. `MergeInventoryStore` reads without overwriting malformed files, saves through a flushed temporary file with a recoverable `.bak`, and backfills missing `IncludedMod.Hash` values using the exact seed-zero xxHash32 algorithm and uppercase unpadded hexadecimal formatting from `Tools/Hasher.cs` and `Tools/xxHash.cs`. Collection add/remove operations expose the C# script/XML/bundle change flags. Twelve regression tests are authored. Transaction-aware vanilla baseline compaction, conflict resolution and C# differential validation remain pending; Cargo has not been run in this authoring environment.
\n\n## Repository inventory

| C# component | Files | C# lines | Rust status |
|---|---:|---:|---|
| `WSCompiler.Core` | 35 | 7,958 | Blob primitives, lexer/parser, RTTI/symbols, semantic validation, instruction emission, function code generation, `.rsblob` assembly and end-to-end compilation have Rust counterparts; differential validation pending |
| `WSCompiler.Cli` | 3 | 325 | Option parsing, settings, compile/check/config execution, JSON/console results, cancellation and transactional output have Rust counterparts; differential validation pending |
| `WitcherScriptMerger.Engine` | 123 | 28,897 | Round-trip-safe method-body comparison, artifact/reference foundations, dependency scope, partial executable merge planner, cache contracts and read-only inventory/output discovery; inventory mutation, preflight, transaction and remaining workflows pending |
| `WitcherScriptMerger` | 91 | 19,349 | egui shell and WitcherScript compiler screen; remaining operational screens pending |
| **Total** | **252** | **56,529** | **Not complete** |

## Ported implementation (batches 001–058)

**Complete C# source counterparts:** 155 of 252. **Partial counterparts:** 17. **Not yet ported:** 80. (Batch 098 completes the last pending engine block of ModFileIndex.cs, which remains a partial counterpart for live app-layer integration.) `BlobBodyComparisons.cs`, `BlobMergeComparison.cs`, `BlobPlanningCache.cs`, `MergeDependencyScope.cs`, `DeclarationCatalog.cs`, `RecoveredFileLayout.cs`, `EnumMergePolicy.cs`, `MergeBuilder.cs`, `MergeDefaultValidation.cs`, `VanillaBaselineStore.cs`, `PathAbsence.cs`, `MergeSourceLocations.cs`, `BlobMergeLifecycle.cs` and `BlobMergeAdoption.cs` and `BlobMergeSymbolOutputs.cs`, `BlobConflictSelection.cs`, `LinkedBlobMergeGroup.cs` and `BlobDependencyAnalyzer.cs`, `BlobMergeValidation.cs`, `ScriptSymbolKey.cs`, `ScriptSymbolKind.cs`, `ScopedScriptMember.cs`, `ModFileIndex.ScopedMembers.cs`, `ScriptSymbolCache.cs` and `RsBlobSymbolReader.cs` and `WitcherScriptSymbolReader.cs` and `ModFileIndex.ScriptSources.cs` and `PrecompiledConflictAnalysis.cs` and `EnumConflictAnalysis.cs`, `ModFileCategory.cs` and `Categories.cs` have source-level Rust counterparts. `BlobMergeArtifacts.cs`, `BlobMergeBuilder.cs`, `BlobMergePlanning.cs`, `BlobMergePlanCache.cs`, `BlobMergeCheckCache.cs`, `MergeInventory.cs`, `MergeInventoryStore.cs`, `UnregisteredMergeOutputs.cs`, `BlobMergePreflight.cs` and `CustomLoadOrder.cs` have focused partial counterparts; Batch 051 ports its XML winner/pairwise variant policy methods only. Batch 052 adds resource-level XML parsing, parameter/tag canonicalization and equipment-rule extraction; Batch 053 adds per-mod declaration aggregation and equipment-section composition; Batch 054 adds cross-mod whole-definition/parameter conflicts and item/equipment-variant competition rows; Batch 055 adds XML tooltip/priority text; Batch 056 adds the POTATO70 index reader and resource extraction core; Batch 057 adds the schema-4 listing cache and parallel scan coordinator; Batch 058 adds tool-job isolation and the native bundle-resource adapter; Batch 059 adds the native process runner; Batch 060 adds Mod.io installed-package discovery and atomic priority reordering plus game-settings folder resolution; Batch 096 adds the vanilla bundle index with sampled fingerprints, cached listing reuse and the vanilla locator wiring; Batch 097 adds CSV merge input staging with strict decoding, effect-slot move carrying and conflict row recording; Batch 098 completes the ModFileIndex merge-check preparation with the semantic preflight scan, recovered-script pruning and the ModFile-to-conflict-file projection; Batch 099 adds the Inspector launch snapshot and context with revision hashing and load-order settings parsing; Batch 100 adds the priority trade-off tooltips over bundle assets and blob wrappers; Batch 101 adds the KDiff3 merge-tool run with argument building and the game launcher with Steam detection; Batch 102 adds the W3Bundle/wcc_lite packer wrapper with migration, validation and terms consent; Batch 103 adds the application update pipeline with release selection, the weekly checker, the update store and the Nexus GraphQL response parsing; Batch 104 adds the keyboard shortcut table with validation and rollback, the live-text binding registry and the scan-progress record; Batch 105 adds the portable settings with the embedded defaults, legacy import and atomic saves; Batch 106 adds the application path helpers with the merged-mod-name prompt and the Inspector launch flow with abandoned-context pruning; Batch 107 adds the CustomLoadOrder conflict queries, Mod.io appending and the mods.settings persistence; Batch 108 adds the transaction-aware vanilla-baseline compaction on inventory saves and Batch 109 wires the repeated-`stackable` recovery orchestration into the XML loaders and Batch 110 routes the precompiled conflict reports through the UiText catalog and Batch 111 wires the Mods and load order screen onto the ported engine modules and Batch 112 connects the Conflict analysis screen to the shared scan state and Batch 113 wires the Tools and recovery screen onto the game launcher and tool validation modules and Batch 114 connects the Settings screen to the portable AppSettings editor and Batch 115 shows the blob-merge readiness view over the preflight scan and Batch 116 wires the blob-merge execution flow with KDiff3 text merges through the shell and Batch 117 activates the UiLanguage setting and live language switching and Batch 119 adds the keyboard-shortcut editor over the portable settings and Batch 120 wires the appearance keys with live theme switching and Batch 121 fixes the inverted SourceDirectory rule, wires the settings path into the preflight and runs the merge pipeline end to end against the real installation in a sandbox, and Batch 122 adds the decompiler differential corpus: all 21 installed mod blobs recover byte-identically, and Batch 123 matches the C# diagnostic ordering (deferred W001 warnings before C005 assembly errors) and documents the shared decompiler defect behind the C005 merge abort; Batch 124 runs the whole suite with the full-tree case for 84 passing checks; Batch 125 removes the remaining "port in progress" UI and refreshes the per-subsystem status data; Batch 126 clears the last rustc warnings; Batch 127 takes clippy to zero and fixes a Windows-only separator bug in the replaceable-output check; Batch 128 re-runs the whole suite after those rewrites for 84 passing checks; Batch 129 makes the published repository Rust-only while keeping the reference on disk. Batch 061 adds the ModFileIndex scan core: conventional and Mod.io source discovery, scan planning, bundle coordination, indexed file registration, opaque rsblob conflicts and DLC bundle resource indexing, plus a case-insensitive game-folder lookup shim for Linux installations. The index was exercised against a real game installation (25 custom DLC sources, 29 indexed bundles, 7,590 DLC resource records and the shared strings.list conflict). Semantic symbol reading, XML definition comparison and merge-check preparation remain pending. Batches 027–028 add XML parsing and XmlSerializer-shaped writing, opaque BlobMergeState preservation, change tracking, legacy xxHash32 source-hash backfill, recoverable inventory saving, safe unregistered-output discovery and definite path-absence checks. Batch 029 adds moved-source folder resolution, manifest-hash matching, ambiguity detection, lifecycle change classification and output-removal scopes. Batch 030 adds inventory-backed adoption of ordinary script merges, guarded output hashes and restoration of original contributing-mod ownership. Batch 031 adds complete symbol-output indexing and resolved-input preflight checks for selection failures, output ownership/collisions, edited prior compiled outputs and readiness projection. Batch 032 adds the conflict-selection rules and fixed-point linked-conflict grouping, including source filtering, shared-input/output footprints, stable selection/layout keys and Windows-style vanilla/DLC display paths. The preflight orchestration and merge transaction orchestration are ported and wired into the shell (batches 111–117); live scanner deep-integration items remain documented platform limits. The differential suite passes 84 checks with the full-tree case enabled, including three installed mods compiled against the REDkit vanilla tree with byte-identical .rsblob output and the opt-in full 1,524-file vanilla-tree compile (Batch 118).

- Added a Cargo workspace with `wscompiler-core`, `wscompiler-cli`, `smr-engine` and `smr-app`.
- Ported `.rsblob` metadata/table reader and core data structures.
- Ported bytecode opcode IDs, operand formats, runtime-size overrides and instruction decoding.
- Ported UTF-8/UTF-16 BOM-aware text decoding and blob type-name formatting.
- Ported shared load-order fact rules, operator IDs/symbols and expression precedence.
- Ported UTF-16-indexed lexer, token model, shared AST and compiler problem record.
- Ported the recursive-descent parser, including declaration-only mode, dependency inspection, defaults, statements, expressions and source-line rules.
- Ported RTTI slim-record and line-oriented XML parsing, including the original embedded 882,867-byte native RTTI resource.
- Ported compiler types, ordered symbol registries, script/native enum and class registration, inherited member lookup, native property/function binding and event return-type handling.
- Ported compiler type/string/import table index assignment and unknown-type diagnostics.
- Added a native egui application shell and a functional native egui compiler screen for WitcherScript with project/vanilla/reference/RTTI/output inputs, compile/check actions, background execution, cooperative cancellation, atomic output writing and structured diagnostics. Other feature screens remain read-only until their Rust workflows are implemented.
- Ported `Emit.cs` to a byte writer/instruction emitter with explicit runtime-size calculations and REDkit varints.
- Ported `Assembler.cs` to generate `.rsblob` containers, including declaration planning, class ordering, function bodies, defaults, import tables and the trailing name table.
- Added a `wscompiler-cli` crate with option parsing, settings persistence, full compile/check/config execution, stable JSON/console diagnostics, exit codes and transactional output replacement. Added the `wscompiler` executable target and cooperative SIGINT/console cancellation.
- Added a source SHA-256 manifest to guard the C# reference baseline.
- Added persistent body-comparison artifacts with SHA-256 integrity, GZip storage, bounded memory/disk retention, engine-fingerprint invalidation and cache-corruption recovery.
- Added compiler-reference discovery for active `.rsblob` inputs, saved copies of disabled blobs, declaration-only disabled/retained loose sources and ordinary loose script directories.
- Added merge comparison context labels and short-lived comparison-file directories with .NET-compatible UTF-16 path-length checks and temporary-root fallback.
- Added RTTI-backed declaration/provider lookup, inherited method/field resolution, signature/full-body dependency analysis and conservative per-file/whole-blob dependency-scope closure for merge invalidation.

## Batch 011 details

Original C# files completed:

- `src/WSCompiler.Core/Compilation.cs` — connected parsing, reference preparation, semantic validation, assembler invocation, W001 warning emission, N001 collision diagnostics and cancellation.
- `src/WSCompiler.Cli/Program.cs` — connected help/version/config/compile/check execution, settings lookup, JSON and console output, exit codes, output transaction and process cancellation handlers.

Rust additions and changes:

- `compiler.rs`: `CompilationResult`, end-to-end directory/source compile APIs, assembler integration, post-assembly collision checking and cooperative cancellation.
- `wscompiler-cli/src/lib.rs`: `run`, `run_with_context`, CLI diagnostics and transactional output commit.
- `wscompiler-cli/src/main.rs`: standalone executable with Unix SIGINT and Windows console-control handling.
- `smr-engine/src/lib.rs`: UI-independent `CompilerRequest` that runs with the shared cancellation token.

Regression tests were added for end-to-end enum-only compilation, result success semantics, pre-cancellation, JSON errors, check-only non-writing behavior, successful CLI output and overwrite protection.

## Batch 016 details

Original C# recovery components completed:

- `Recovery/ScriptWriter.cs` — deterministic export of `scripts\all.ws`, type declarations, class/state files, global functions and per-owner annotation files. Ported enum/struct/class/property/default/function formatting, compiled flag comments, bytecode-size accounting, source labels and body decompilation integration.
- `Recovery/RecoveredModule.cs` — completed `BlobDecompiler.Recover` orchestration. It reads the blob, resolves selected-game enum values, preflights function bytecode and literals, rejects unsupported declaration metadata, exports and reparses individual source documents, restores binary defaults and annotation function flags, and returns merge-safety issues.

Rust additions:

- `recovery/script_writer.rs`: `ScriptWriter`, `ScriptDocument`, deterministic document grouping and source formatting.
- `recovery/blob_decompiler.rs`: `BlobDecompiler::recover`, `recover_with_enums`, conservative function/declaration checks, literal round-trip validation, source parsing, binary-default attachment and compiled function-flag restoration.
- `FunctionKind` now implements `Hash` for stable annotation-to-compiled-function matching.
- Public crate exports expose the document writer and blob recovery API.

Five regression tests were authored for document grouping, class/type output, annotation output and unknown flag preservation, cross-platform source labels, literal round-trip rejection and recovery of a valid empty compiled blob. Static checks pass. Cargo compilation, test execution and C# differential recovery remain pending because the authoring environment has no Rust or .NET toolchain.

## Batch 014 details

Original C# component covered across batches 014–015:

- `Recovery/Decompiler.cs` — completed Rust method-level counterpart in `recovery/decompiler.rs`.

Implemented expression paths:

- Integer, compact-byte, float, string, name, boolean and null literals, including the original invariant float spelling and delimiter escaping.
- Local, parameter, object, bindable, default, `this`, engine singleton and parent references.
- Context/member access, struct member type lookup, current-owner and state-class identity handling.
- Global/final, virtual, entry, wrapped-original and virtual-parent function references; native operator IDs are reconstructed as source operators.
- Assignment, conditional, typed equality tests, allocation/deletion and struct constructor expressions.
- Dynamic and primitive casts, enum/int/string conversions, compact signed enum values, enum constant substitution and implicit conversion metadata.
- Dynamic/static array and map operation recovery, including map boolean result types and array element type inference.
- Original precedence/parenthesis behavior, nested expression limits, function runtime-size validation and unsupported-opcode errors.

Added eight authored regression tests for literals/float spelling, byte storage width and quote escaping, enum constant resolution, native operator recovery, nested operator precedence, dynamic-array/map typing, malformed expression streams and blob-derived member/local types. Static source/API/opcode/delimiter checks pass. Rust compilation and tests remain unexecuted because this environment has no Rust toolchain.

`ControlFlowComparison.cs` was still outstanding at Batch 014 and is now ported in Batch 017. `ScriptWriter.cs` and `BlobDecompiler.Recover` were completed in Batch 016; runtime and differential validation remain pending.

## Batch 015 details

`src/WSCompiler.Core/Recovery/Decompiler.cs` is now represented by the full Rust
method surface in `recovery/decompiler.rs`, completing the partial Batch 014
expression port.

Implemented:

- `decompile_body` and `is_body_complete` with runtime-size validation and
  merge-safety reporting for unsupported control flow.
- Statement extraction for line markers, no-ops, save points/latent values,
  jumps, conditional branches, returns and switch/case/default instructions.
- Runtime-offset index and backward-jump maps, including the function-end
  sentinel and switch-label chain resolution.
- Structured `if`/`else`/`else if`, `while`, `do/while`, `for`, `switch`,
  `break` and `continue` reconstruction.
- Original line-gap behavior, tab indentation, enum restoration for return
  values and switch labels, and explicit comments for unrecognized jumps.

Eight new regression tests cover linear statements/returns, latent save-point values, `if`, `if/else`,
while/do-while, `for`, switch label chains and incomplete unknown jumps. A malformed nested-string
assertion in one existing Batch 014 test was corrected during review.

Static checks pass. Rust compilation, tests, formatting, runtime recovery and
C# differential validation remain pending because Rust/Cargo/.NET are absent
from the authoring environment.

## Batch 013 details

Original C# recovery components represented:

- `Recovery/BlobComparison.cs` — canonical function identity/contracts and symbolic instruction normalization after resolving names, types, function references and jump targets.
- `Recovery/EnumResolver.cs` — selected-game enum extension numbering, automatic-member detection, compact signed-byte enum decoding and automatic-numbering safety checks.
- `Recovery/GameScripts.cs` — six-level game-script folder discovery and recursive vanilla script enum loading with a case-insensitive cache.
- `Recovery/DefaultSource.cs` — inheritance-aware field type lookup and source default emission guarded by parse-and-rebuild equality against the original recursive binary default node.
- `Recovery/RecoveredModule.cs` — records, merge-safety predicates and source-file projection were ported in batch 013; `BlobDecompiler.Recover` orchestration was completed in batch 016.
- `Recovery/SourceWriter.cs` — canonical declaration, statement, expression, type, modifier, annotation, default and quoting output with the original four-space indentation and explicit expression parenthesization.

Added regression tests for enum extension numbering, signed compact enum values, source writer formatting/float round trips, blob contract JSON ordering, normalized float instruction bits, recovery merge-safety semantics, game-script folder discovery and default-value source round trips. These tests are authored but cannot be executed until a Rust toolchain is available.

`ControlFlowComparison.cs` is now represented in Rust in Batch 017. `Decompiler.cs`, `ScriptWriter.cs` and `BlobDecompiler.Recover` are also represented in Rust. No byte-for-byte compiler or recovery parity claim is made.

## Batch 012 details

- Replaced the WitcherScript compiler placeholder with `smr-app/src/compiler_screen.rs`.
- Added inputs for project scripts, vanilla scripts, multiple references, optional RTTI and output `.rsblob`.
- Added Compile and Check only modes. Compile reuses the CLI's tested transactional output writer; Check runs the same backend without writing.
- Added a background worker thread, shared cancellation token, channel-based result delivery and periodic egui repaint while active.
- Added structured diagnostic rendering with severity, code, file, line and message, plus elapsed time and output information.
- Added validation for required directories, references, RTTI and output overwrite state.
- Added screen-state and required-directory unit tests.
- Native file/folder browse dialogs and stage-level progress events remain pending; paths are currently entered or pasted and the backend exposes only completion/cancellation state.

## Batch 005 details

Original C# counterparts ported in this batch:

- `Standalone/Duplicates.cs`
- `Standalone/IncompleteClasses.cs`
- `Standalone/DefaultValues.cs`
- `Standalone/Extensions.cs`
- `NameCollisions.cs`

Rust support files added:

- `duplicates.rs`
- `incomplete_classes.rs`
- `default_values.rs`
- `extensions.rs`
- `name_collisions.rs`
- `Diagnostic` record in `compile_problem.rs`

Behavior includes original declaration exclusions and diagnostic order, base-to-derived missing-method reporting, recursive default-value conversion, REDkit numeric-prefix checks, exact annotation pass order/early exits, and FNV-1a collision reporting for emitted blob names. The float-default formatter normalizes shortest round-trip digits to .NET invariant `Single.ToString("R")` exponent thresholds.

## Batch 006 details

Original C# files covered:

- `src/WSCompiler.Core/BlobReferences.cs` — fully represented by `blob_references.rs`.
- `src/WSCompiler.Core/Compilation.cs` — was partially represented by `compiler.rs` at batch 006; completed in batch 011 with assembler invocation, cancellation and post-emission name-collision integration.

Behavior implemented in `blob_references.rs`:

- Converts blob enum, struct, class, global function, added-method and added-field declarations into the shared AST.
- Preserves the original flag masks for imports, const/saved/bindable fields, visibility, function specifiers, out/optional parameters and body-presence semantics.
- Parses nested array/map reference type encodings and strips handle/pointer prefixes with the original one-prefix behavior.
- Extracts owner/type/enum/function/field/method dependency keys from blob tables and virtual-call bytecode, preserving first-seen ordinal de-duplication.
- Validates virtual-call name-table references while matching the original optional owner-type behavior for imported references.

Behavior implemented in `compiler.rs`:

- Recursively reads `.ws` inputs and retains deterministic case-insensitive path ordering.
- Supports declaration-only vanilla/reference parsing, `.ws` references, `.rsblob` references and pre-parsed reference sources.
- Recreates the semantic stage order: duplicate checks, enum extension, type registration, omitted-parent recovery, RTTI registration, unknown-type checks, member binding, annotation checks, default validation and warning collection.
- Preserves diagnostic codes and the reference severity distinction (`R002` warning vs `R003` error); exposes deferred `W001` warning records for post-assembly reporting.
- Returns `PreparedCompilation`, which is now consumable by `Assembler::assemble_prepared`; compiler-level orchestration and diagnostic integration remain pending.

The CLI argument parsing and settings JSON contracts were ported in batch 007; executable command orchestration and transactional output were completed in batch 011.

## Batch 007 details

Original C# files covered:

- `src/WSCompiler.Core/Standalone/Emit.cs` — fully represented by `emit.rs`.
- `src/WSCompiler.Cli/CompileOptions.cs` — option parsing, duplicate-option rules, path normalization, check-only restrictions, output naming and reference/output collision checks.
- `src/WSCompiler.Cli/CompilerSettings.cs` — settings location, BOM-aware JSON loading, default vanilla path handling and pretty JSON persistence.
- `src/WSCompiler.Cli/Program.cs` — was partially represented by `wscompiler-cli` at batch 007; completed in batch 011 with command execution, process cancellation, atomic output writing and compile/check integration.

`emit.rs` includes the instruction model, runtime-size calculation, function-reference sentinels, little-endian `BlobWriter`, signed REDkit compressed integers, UTF-8 string payloads and opcode-specific operand serialization. Rust unit tests cover integer boundaries, UTF-8 byte lengths, runtime widths, operand order and function headers.

The CLI contract crate is intentionally not allowed to claim a successful full compile from the preparation result alone. The executable workflow will connect preparation, assembly, cancellation, post-assembly diagnostics and transactional output in batch 011.


## Batch 008 details

Original C# files started in this batch:

- `src/WSCompiler.Core/Standalone/CodeGen.cs` — function-scope local collection; statement emission; if/while/do/for/switch control flow; break/continue; return/delete; loop/switch nesting; runtime-offset jump fixups; identifier/field lookup; visibility checks; expression type inference; implicit/explicit conversion rules; enum constant sizing; and import-call stubs.
- `src/WSCompiler.Core/Standalone/CodeGenExpr.cs` — literals, local/parameter/field/global-object references, member/index access, unary/binary/assignment/ternary/cast/new expressions, short-circuit operators and compound assignment.

The implementation preserves the C# prefix-instruction order, function-scope local behavior, reverse initialization order for comma-separated locals, switch case grouping, loop `continue` targets, and VM runtime-size-based relative jump calculations. Function-call binding and emission were completed in batch 009.

## Batch 009 details

`src/WSCompiler.Core/Standalone/CodeGen.cs` and `CodeGenExpr.cs` now have complete Rust method-level counterparts in `crates/wscompiler-core/src/codegen.rs`.

Implemented call paths:

- Global function calls, imported function references and recursive/current-function references.
- Implicit-this, object, `super`, `parent` and `virtual_parent` method dispatch.
- Wrapped class/global method dispatch, including entry-function opcodes.
- Signature-aware argument conversion, opaque native argument passthrough and missing-argument Nop slots.
- Array `Size`, `Clear`, `PushBack`, `PopBack`, `Insert`, `Remove`, `RemoveFast`, `Contains`, `FindFirst`, `FindLast`, `Resize`, `Grow`, `Erase`, `EraseFast` and `Last` operations.
- Reference-optimized array operations when the argument is a writable local, parameter, field, member or index.
- Map `Clear`, `Size`, `Contains`, `Erase`, `TryGet` and `Key` operations. `TryGet` requires a writable output expression with the exact map value type; output is emitted without a conversion.
- Struct constructor argument emission in declared field order.
- Call-result type inference for global/method/wrapped functions, array/map methods and constructors.
- Deferred entry-function usage warnings returned on `CompiledBody` for the assembler to associate with the source file.

Nine regression tests were added for global calls, object virtual dispatch, `super`/`parent`/`virtual_parent` dispatch, entry warnings, wrapped calls, array calls and reference fast paths, writable map `TryGet` and struct constructors. Static source/API/opcode/delimiter checks pass. Tests and compilation remain unexecuted because the environment has no Rust toolchain.

## Batch 010 details

`src/WSCompiler.Core/Standalone/Assembler.cs` now has a Rust counterpart in `crates/wscompiler-core/src/assembler.rs`.

- `Assembler::assemble` accepts an existing symbol environment and project source files; `Assembler::assemble_prepared` accepts `PreparedCompilation`.
- Declaration planning and class ordering follow the original C# traversal and first-use string/import table order.
- Enum, struct, class, function, field, default and imported-reference sections are serialized with the original `.rsblob` header and trailing name-table offset.
- `FunctionCompiler::compile_detailed` preserves single-exception versus accumulated-statement-error reporting and retains warnings emitted before a later compile failure; `AssemblyFailure` carries both errors and deferred warnings.
- Rust reader round-trip tests cover empty and populated container shapes, parent/child class order and source-default replacement order.

At batch 010, `Compilation.cs` and `Program.cs` were still partial. Batch 011 completes their Rust execution path; differential tests and toolchain validation remain outstanding.

## Batch 022 details

Original C# components covered:

- `Merging/MergePlan.cs` — added the executable Rust `MergePlanner::create` path in `smr-engine/src/merge_planner.rs`. It validates selected module identities/read-only mod.io sources, expands related loose files by vanilla path and affected definitions, applies conservative unparsed-source dependency checks, groups declaration origins, merges class headers/fields/methods/defaults/hints, merges enum members independently, orders wrappers, creates deterministic output files, applies edited-file overrides while retaining compiled metadata, protects implicit compiled enum values, adds external compiled-provider edges, computes caller/dependency compile closure, recursively includes loose callers and replans to a fixed point, and exposes compiler reference/loose compilation reference discovery.
- `Merging/RecoveredFileLayout.cs` — `combine_recovered_files` groups recovered local declarations by owner and compile mode, creates safe deterministic filenames and preserves declaration/owner order.
- `Merging/EnumMergePolicy.cs` — completed source-level port of implicit enum-number validation, including a dedicated typed `EnumRenumberingError` carrying the enum name and preserving the original message.

Rust additions:

- `merge_planner.rs`: `MergePlanner::create` and recursive `create_scoped`, deterministic `Origin`/`Part` grouping, C#-compatible declaration keys and option IDs, normalized body comparison only when all sides have verified comparison artifacts, manual source choice identity/annotation checks, compiled metadata restoration, class/member/default/hint merge, typed retained-default fingerprints, enum member merge, wrapper ordering, selected and related loose-file inclusion, recursive loose-caller inclusion to a fixed point, .NET-style ordinal-ignore-case matching, UTF-16 filename sanitization, output layout, external blob edges, compile closure, conservative unparsed-source checks, `reference_mods` and `loose_compilation_references`; implicit enum renumbering returns a typed `EnumRenumberingError`.
- `lib.rs`: exports `MergePlanner`, `MergePlannerError`, `reference_mods` and `loose_compilation_references` for UI-independent engine consumers.
- `merge_plan.rs`: records remain the shared data contract; executable planning lives in `merge_planner.rs`.

Seventeen regression tests are authored for selected-module validation, independent class-field merging with vanilla fill, related loose-file inclusion, identical body deduplication, conflicting body choices, enum member composition and typed renumbering rejection, external compiler references, transitive loose compilation references, wrapper ordering, recursive loose-caller expansion, additional caller files from already-included modules, read-only mod.io rejection, typed retained-default equivalence, recursive type-name normalization, .NET-style ordinal-ignore-case behavior and UTF-16 filename sanitization. Static checks and cumulative patch application pass. Rust formatting/build/test execution and C# differential tests remain unverified because this environment has no Rust/Cargo/.NET toolchain. No byte-for-byte parity claim is made.

## Validation

| Check | Result |
|---|---|
| Original source SHA-256 manifest | Passed (`scripts/verify-csharp-reference.py`) |
| Static opcode/operator/precedence/lexer-punctuation comparison | Passed (`scripts/verify-port-mappings.py`) |
| Static parser grammar comparison | Passed (`scripts/verify-parser-port.py`) |
| Static RTTI/symbol/type-table comparison | Passed (`scripts/verify-semantic-port.py`) |
| Static batch 005 source/API/diagnostic comparison | Passed (`scripts/verify-batch-005.py`) |
| Static batch 006 blob-reference/compiler-preparation comparison | Passed (`scripts/verify-batch-006.py`) |
| Static batch 007 emitter/CLI contract comparison | Passed (`scripts/verify-batch-007.py`) |
| Static batch 008 codegen API/opcode/delimiter comparison | Passed (`scripts/verify-batch-008.py`) |
| Static batch 009 call-resolution/API/opcode/regression-source comparison | Passed (`scripts/verify-batch-009.py`) |
| Static batch 010 assembler/source/API/section comparison | Passed (`scripts/verify-batch-010.py`) |
| Static batch 011 compiler orchestration/CLI/output transaction comparison | Passed (`scripts/verify-batch-011.py`) |
| Static batch 012 egui compiler workflow/API wiring comparison | Passed (`scripts/verify-batch-012.py`) |
| Static batch 013 recovery foundation comparison | Passed (`scripts/verify-batch-013.py`) |
| Static batch 014 expression decompiler comparison | Passed (`scripts/verify-batch-014.py`) |
| Static batch 015 statement/control-flow comparison | Passed (`scripts/verify-batch-015.py`) |
| Static batch 016 source-document export/blob-recovery comparison | Passed (`scripts/verify-batch-016.py`) |
| Static batch 017 control-flow comparison/API/opcode/delimiter comparison | Passed (`scripts/verify-batch-017.py`) |
| Static batch 018 blob-body comparison preparation/API comparison | Passed (`scripts/verify-batch-018.py`) |
| Static batch 019 artifact cache/reference discovery/comparison file contracts | Passed (`scripts/verify-batch-019.py`) |
| Static batch 020 merge-plan contracts/declaration identities/wrapper-selection/cache-composition checks | Passed (`scripts/verify-batch-020.py`) |
| Static batch 021 RTTI-backed declaration/dependency-scope checks | Passed (`scripts/verify-batch-021.py`) |
| Static batch 022 merge planner/conflict/member/output/reference contracts | Passed (`scripts/verify-batch-022.py`) |
| Embedded RTTI resource SHA-256 equality | Passed |
| Rust unit tests authored | Yes; execution pending |
| `cargo fmt --all -- --check` | Not run — Rust toolchain unavailable in authoring environment |
| `cargo check --workspace --all-targets` | Not run — Rust toolchain unavailable |
| `cargo test --workspace --no-fail-fast` | Not run — Rust toolchain unavailable |
| C# vs Rust differential tests | Pending — original C# executable/toolchain unavailable here |
| Windows/Linux GUI smoke tests | Pending |

No byte-for-byte parity claim is made by the current port. The C# source remains the source of truth until the Rust workspace builds and differential fixtures pass.

## Next batch

Batch 026 should connect saved execution-plan validation to the live scan/index model, then continue into merge inventory integration and merge preflight. Then port conflict adoption and transactional blob output with rollback. Capture C# golden merge-plan fixtures and compare full deterministic source/plan outputs before claiming compatibility.

## Batch 017 details

Original C# recovery component completed:

- `Recovery/ControlFlowComparison.cs` — ported as `recovery/control_flow_comparison.rs`.

Implemented:

- `ControlFlowContext` construction from source declarations plus embedded native RTTI, with script declarations taking precedence for fields and methods.
- Inheritance-aware field and function-signature lookup, state-machine receiver metadata, generic array/map type-name conversion and merged native/script enum values.
- Reachable control-flow graph construction with breadth-first node numbering, independent of physical jump layout.
- Forwarding of line/target/no-op/jump nodes, including explicit empty-loop nodes for jump-only cycles.
- Conditional, return, switch, switch-label and default nodes with strict runtime-boundary checks.
- Prefix-expression canonicalization for literals, fields, contexts, assignments, conditionals, constructors, calls, operators, enum conversions, casts, arrays, static arrays and maps.
- Typed enum constant/conditional normalization, negative integer and short-circuit grouping normalization, nested map type parsing, .NET-compatible UTF-16 expression lengths and System.Text.Json string escaping.
- Normalization counters for ignored encoding differences and unreachable statements.

Nine Rust regression tests were authored for canonical return graphs, jump forwarding, BFS conditional numbering, enum normalization, imported-function identity, nested map types, inherited declaration context, JSON escaping and UTF-16 string lengths. Static source/API/opcode/delimiter checks pass. Cargo compilation, test execution and C# differential graph comparison remain pending because the authoring environment has no Rust or .NET toolchain.


## Batch 018 details

Original C# workflow partially ported:

- `WitcherScriptMerger.Engine/BlobMerging/BlobBodyComparisons.cs` — round-trip-verified method-body comparison preparation.

Rust additions:

- `smr-engine/src/blob_merging.rs`: merge conflict/option/plan contracts, merge-body comparison identity, scan-local attempt/comparison/artifact caches, eligibility and attempt identity, Vanilla-first mod processing, partial-class comparison inputs, lazy compiler-reference preparation, original-source compile, conservative blob recovery, recovered-source recompile, function contract comparison, declaration-aware control-flow graph comparison, all-sides-or-nothing result publication and progress callbacks.
- `smr-engine/src/lib.rs`: public exports and updated subsystem progress states.
- `smr-app/src/main.rs`: updated overview and blob-merge screen messaging to reflect the actual engine capability without enabling incomplete merge actions.

Seven regression tests were authored for eligibility filtering, attempt reuse, repeated-input identity, .NET-compatible UTF-16 ordinal sorting, compiled-flag-aware declaration identity, method key parsing and environment input filtering. At the end of Batch 018, persistent artifacts and `BlobMergeBuilder.CompilerReferences` input discovery remained outstanding; Batch 019 adds focused Rust counterparts for both. The complete merge planner and transactional merge workflow are still not ported.

Static checks and repository integrity checks are recorded in the Batch 018 validation log. Rust compilation, test execution and C# differential execution remain pending because this environment has no Rust/Cargo/.NET toolchain. Byte-for-byte parity is not established.


## Batch 020 details

Original C# components covered in focused slices:

- `Merging/MergePlan.cs` — Rust counterparts for `MergeModule`, `MergeConflict`, `MergeChoice`, `MergeNotice`, `MergeWrapper`, `MergeEdge`, `MergeSourceFile`, `PlannedFile`, `MergePlan`, `NeedsCompilation`, `CompiledDefinitions` and the item `Key` function. The 997-line `MergePlanner.Create`/`CreateScoped` conflict/member/default/dependency algorithm remains unported.
- `Merging/DeclarationCatalog.cs` — completed source-level catalog behavior: built-in globals and RTTI properties, provider selection, inherited method/field lookup, native wrapper detection, type inference and full/signature-only dependency traversal. Differential validation remains pending.
- `Merging/MergeDependencyScope.cs` — completed `Create` dependency-scope graph construction, including per-file loose nodes, indivisible blob nodes, path/name overlap expansion, external blob edges, unparsed-source conservatism and transitive provider closure. Differential validation remains pending.
- `BlobMerging/BlobMergePlanning.cs` — compiled-function path conversion, wrapper eligibility filtering over caller-resolved load-order facts, monotonic minimal-selection loop and custom-wrapper-order cache bypass ported. `LoadedBlobMerge`, file-index analysis, load-order calculation and additional-module recovery integration remain unported.
- `BlobMerging/BlobMergePlanCache.cs` — deterministic Rust-specific plan identity and in-memory composition of independent cached plans ported. Persistent `SavedExecutionPlan` serialization, loaded-input/scope invalidation, observed-source checks and inventory fingerprints remain unported.
- `BlobMerging/BlobPlanningCache.cs` — saved comparison/attempt snapshots and restore operations added to the existing scan-local cache.

Rust additions:

- `declaration_catalog.rs`: declaration/definition symbols for classes, enums, fields, functions, imports, wrappers and state-machine class identities.
- `merge_plan.rs`: merge-plan records, compiled-file detection, compiled definitions and stable item keys. The full planner algorithm is explicitly not claimed complete.
- `blob_merge_planning.rs`: `CompiledFunctionPaths`, escaped `ScriptSymbolKey.Function` generation, wrapper candidate filtering and the recover/replan loop that terminates when selection stops growing.
- `merge_plan_cache.rs`: dependency-scope composition, SHA-256 plan identity with sorted selected mods/choices/overrides, independent-plan checks for output paths/source files/defined-used symbol intersections, plan composition, and cached comparison/attempt snapshots.
- `declaration_catalog.rs`: RTTI-backed providers and fields, script/native hierarchy maps, inherited method/field resolution, native wrapper detection, signature/full dependency analysis across declarations, statements and expressions.
- `merge_dependency_scope.rs`: `MergeDependencyScope::create`, loose-file splitting, whole-blob nodes, affected-node expansion, external-edge inclusion, unparsed-source fallback, transitive dependency closure and scope output records.
- `blob_merging.rs`: `BlobPlanningCache::restore`, `saved_comparisons` and `saved_attempts`.

Authored regression tests cover declaration identity rules, import/wrapper filtering, state-class keys, compiled-only definitions, escaped symbol paths, wrapper eligibility, iterative selection, recovery failure, deterministic plan identity, cache hit/build counts, safe independent-plan composition, shared-output/source/symbol rejection and comparison-cache restoration.

Static source/API checks through Batch 020 pass. Rust compilation, formatting and test execution remain unavailable because this environment has no `rustc`/`cargo`; C# differential testing is also pending. The plan cache is Rust-specific and in-memory only; it is not cross-readable with the C# JSON cache. No byte-for-byte parity claim is made.

## Batch 019 details

Original C# components covered:

- `BlobMergeBuilder.CompilerReferences` — ported as a focused resolver in `smr-engine/src/compiler_references.rs`; the full builder remains partial.
- `BlobMergeArtifacts` — body-comparison artifact persistence ported as a specialized subset in `smr-engine/src/artifacts.rs`; generic plan/recovery artifact serialization remains outstanding.
- `BlobMergeComparison.cs` — comparison context labels and temporary comparison files ported in `smr-engine/src/blob_comparison.rs`.
- `BlobBodyComparisons.cs` — persistent cache reads/writes connected to the existing all-sides-or-nothing round-trip comparison path.

Rust additions:

- `artifacts.rs`: versioned body-comparison payloads, SHA-256 digest validation, GZip compression/decompression, engine fingerprint namespacing, memory cache, 128-MiB payload limit, 64-file/32-MiB disk pruning, corrupt-entry removal and non-fatal cache writes.
- `compiler_references.rs`: active blob path inputs, saved/disabled blob declaration extraction, retained loose merge declaration-only parsing and ordinary loose scripts-directory references.
- `blob_comparison.rs`: original item-key mapping, replacement/wrapper path lookup, KDiff3-safe short file names, UTF-16 path-length limit, temp-root fallback and RAII cleanup.
- `blob_merging.rs`: `prepare_with_artifact_cache` and no-progress variant; cache failures remain misses and never publish partial conflict results.

The Rust artifact payload is a versioned binary record for the three-string `MergeBodyComparison` contract, stored in a SHA-256-prefixed GZip stream. Its engine fingerprint is intentionally distinct from the C# generic JSON artifact cache, so the two implementations do not attempt unsafe cross-reading. The fingerprint must be bumped if the Rust payload or comparison semantics change.

Regression tests were authored for persistent round-trip, identity isolation, checksum corruption recovery, engine fingerprint invalidation, stale-engine pruning, SHA-256 known vectors, active blob references, disabled/retained loose references, path-boundary behavior, comparison labels, UTF-16 path fallback and temporary-file cleanup. Static checks pass. Cargo formatting/build/tests and C# differential execution remain unverified because this environment has no Rust/Cargo/.NET toolchain. Byte-for-byte compatibility is not established.


## Batch 026 details

Original C# component:

- `src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeCheckCache.cs` (426 lines): saved readiness records, source snapshots, settings/inventory/output fingerprints, changed-source relevance checks, bounded versioned JSON-envelope persistence and cache filtering.

Rust additions:

- `crates/smr-engine/src/blob_merge_check_cache.rs`: `DeferredText`, `BlobMergeReadiness`, `SavedBlobMergeSource`, `SavedBlobMergeScope`, `SavedBlobMergeChecks`, `BlobMergeCheckValidationContext` and `BlobMergeCheckCache`.
- `crates/smr-engine/src/lib.rs`: public module and contract exports.
- `scripts/verify-batch-026.py`: static source-contract and delimiter checks.

Implemented:

- PascalCase serializable readiness, deferred-message, source, scope and saved-result contracts.
- Rust-specific version-1 JSON-envelope cache with SHA-256 payload integrity and a 32 MiB bound. It is intentionally not read-compatible with the C# version-4 cache because Rust output paths are root-relative and the record contract differs.
- Cache path identity based on normalized Mods and inventory paths, plus a separate Rust semantic fingerprint.
- Atomic temporary-file replacement and harmless cache-miss behavior for missing, oversized, malformed, mismatched or corrupt cache data.
- Global validation of cache identity, Mods/vanilla/inventory roots, managed-inventory fingerprint, vanilla path snapshot, input hashes, interrupted-update state, unknown Mod.io state and managed output-path safety.
- Per-selection validation of settings and inventory fingerprints, placement context, source identities/paths/input hashes, output presence and changed-source relevance.
- Changed sources are retained only when their inspected declarations, mentions and paths are disjoint from the selection's dependency scope. Unknown/unreadable changed-source facts invalidate the affected result.
- Recovery failures are retained only for mod names still represented by retained readiness results.

Twelve regression tests cover PascalCase readiness serialization, disk round-trip, irrelevant/relevant/unreadable changed sources, unknown Mod.io state, settings/inventory invalidation, output presence and path containment, interrupted updates, corrupt envelopes, scope-source identity and recovery-failure filtering.

Validation status: C# source is pinned and unchanged; static verification is provided by `scripts/verify-batch-026.py`. Cargo compilation, runtime tests and C# differential tests have not been executed in this authoring environment. The cache API is not yet connected to a live `LoadedBlobMerge` scanner; the scanner must provide current fingerprints and inspected changed-source facts. No C# cache-byte compatibility claim is made.

## Batch 025 details

`BlobMergePlanCache.cs` now has a Rust saved-plan persistence contract in `merge_plan_persistence.rs`. Planned AST data is serializable, cache payloads are SHA-256 checked and GZip compressed, and plan reuse validates global inputs, settings, scoped inventory, source identities/paths, managed output presence and inspected changed-source facts. The validation API is deliberately fail-closed when changed sources cannot be inspected. It is not yet connected to a full `LoadedBlobMerge` scanner. Fifteen regression tests are authored; runtime and C# differential validation remain pending.

## Batch 023 details

Original C# components completed:

- `Merging/MergeBuilder.cs` — candidate directory creation, resolved-conflict and compiled-priority preconditions, output folder validation, input hash/absence checks, loose source writes, cached `.rsblob` reuse, compilation from planned sources, post-compile input revalidation, default preservation verification, output hashing and schema-4 manifest writing.
- `Merging/MergeDefaultValidation.cs` — source and compiled default comparison after output generation, including binary defaults, recursive default nodes, state-class keys and struct defaults.

Partial source component:

- `Merging/VanillaBaselineStore.cs` — canonical vanilla baseline description and SHA-256 fingerprint generation are ported; cache persistence, compacting and installed-file revalidation remain outstanding.

Rust additions:

- `crates/smr-engine/src/merge_build.rs`: `MergeInputFile`, `MergeOutputFile`, `VanillaBaseline`, `BlobMergeManifest`, `MergeBuildResult`, `MergeBuildStage`, `MergeBuildError`, candidate `build`, streaming SHA-256, input verification, managed safe-path resolution, output-folder validation, default verification and vanilla baseline description.
- `crates/smr-engine/src/lib.rs`: exports for the candidate builder and its contracts.
- `Cargo.toml` / `crates/smr-engine/Cargo.toml`: serde and serde_json dependencies for the stable PascalCase manifest contract.

Eight Rust regression tests cover SHA-256 casing, input hash/expected-absence/moved-path verification, absolute and parent path rejection, symlink traversal rejection, invalid output names and missing compiled priority, loose candidate/manifest creation, changed source-default rejection and stable vanilla baseline fingerprints.

Validation status: the implementation was authored against the Batch 022 archive and its C# source. This authoring environment has no Rust/Cargo/.NET toolchain, so `cargo fmt`, `cargo check`, `cargo test` and C# differential checks have not been run here. No byte-for-byte or full workflow parity claim is made.


Batch 029 ports `Merging/MergeSourceLocations.cs` and the non-mutating lifecycle logic from `BlobMerging/BlobMergeLifecycle.cs`. It resolves moved source folders by requiring every recorded `.ws`/`.rsblob` input hash to match, accepts suffix-only folder matches only when unique, validates journal-provided folder mappings, and translates manifest paths through the resolved locations. Lifecycle detection classifies missing/disabled/renamed/changed sources and missing outputs, preserves the original C# ordering of checks, detects renamed output folders, creates case-insensitive removal scopes, and provides recovery/description messages. The API accepts explicit applied-state/journal flags because `BlobMergeTransaction.ReadApplied` and journal recovery are not yet ported; it performs no filesystem mutation. Thirteen regression tests are authored. Cargo and .NET differential validation remain pending.


Batch 030 ports `BlobMergeAdoption.cs` as a focused engine component. It adopts only ordinary script merges explicitly recorded in `MergeInventory.xml`, captures the current output hash as a guarded input, refuses unregistered or ambiguously owned outputs, replaces the temporary loose-output owner with the original contributing mod names, associates adopted merges by path or declaration identity, and combines previous/adopted output hashes case-insensitively. `BlobMergeAdoptionContext` is the subset of `LoadedBlobMerge` consumed by this component; it is not the full live scanner or workflow coordinator. Thirteen regression tests are authored. Cargo and .NET differential validation remain pending.

Batch 031 ports `BlobMergeSymbolOutputs.Create` as a complete source-level counterpart and adds a focused, resolved-input preflight evaluator from `BlobMergePreflight.cs`. Symbol indexing covers class/type keys, state-machine scopes, scoped fields, nested defaults, class methods, annotated/global functions, annotated fields and enums, including the original component escaping and upper-invariant grouping. Preflight applies the C# selection failure ordering, rejects unknown/Mod.IO selections and failed recoveries, checks compiled placement presence, protects loose output paths against collisions unless a previous blob output or ordinary inventory record owns them, detects edited prior compiled outputs, and projects the resolved plan into `BlobMergeReadiness`. The Rust adapter receives a resolved plan, scanner source states and caller-supplied input fingerprint; it does not yet implement the Windows file index, `LoadedBlobMerge` preparation, connected-source recovery, linked conflict grouping, persisted scope validation or full scanner orchestration. Sixteen regression tests are authored. Cargo and .NET differential validation remain pending.


Batch 032 ports `BlobConflictSelection.cs` and `LinkedBlobMergeGroup.cs` as UI-independent engine counterparts. The scanner supplies a `BlobConflictFile` projection with active source names, a shared scan identity and per-file readiness; selection preserves the conventional `content/precompiled.rsblob` and non-Mod.IO rules, required-priority-blob selection, same-scan multi-file validation, linked-group expansion and unchanged-source retention. `LinkedBlobMergeGroup` implements the C# fixed-point join algorithm over shared blob inputs, source files and output paths, re-inspecting after each join, plus stable selection/layout keys, symbol-specific output mapping, Windows-compatible vanilla/DLC display-path projection and wildcard file matching. The caller must still supply the current load-order/source facts, scan identity, inspection callback and connected dependency closure; the full `LoadedBlobMerge` scanner remains unported. Twenty regression tests are authored. Cargo formatting, compilation, runtime tests and C# differential checks have not been executed in this authoring environment.


Batch 034 ports `BlobDependencyAnalyzer.Analyze` and `BlobDependencyReport.Format` as a read-only engine module. It accepts scanner-provided compiled-blob dependency metadata and semantic symbols, applies the original conservative provider-identification rules, accounts for loose-source availability and known enabled states, preserves Mod.io runtime-group behavior and reports duplicate load-order entries while retaining the first. Provider ambiguity is ignored rather than guessed. The report groups requirements by provider and preserves class/type/function distinctions and Mod.io-specific guidance. The module does not parse blobs or scan files; scanner integration remains pending. Sixteen regression tests are authored. Cargo formatting, compilation, runtime tests and C# differential checks have not been executed in this authoring environment.

Batch 035 ports `ScriptSymbolKey.cs` and `ScriptSymbolKind.cs` into a shared `script_symbols` module. It centralizes percent/backslash/slash escaping, global-function scope normalization, empty-component rejection, the exact twelve C# flag values, priority-definition and function-implementation masks, and bitwise flag composition. Existing blob dependency analysis now reuses the shared flag type through a backwards-compatible `BlobScriptSymbolKind` alias. Blob merge planning and symbol-output preflight both use the shared key builder rather than maintaining separate escaping implementations. Eight regression tests cover key normalization/escaping/errors and flag values/masks. Cargo formatting, compilation, runtime tests and C# differential validation remain pending in this authoring environment.


Batch 036 ports `ScopedScriptMember.cs` into `scoped_script_member.rs`. It projects non-import class fields, visibility/editable/const/inlined/saved/binding flags, AddField annotations, state-machine ownership, binary defaults and last-wins source defaults. Nested keyed defaults are flattened into independently keyed members; mixed or unkeyed children remain compound JSON. Fingerprints normalize compiler type names, inherited default types, numeric/Boolean values and typed array nodes, mask field flags with `0x1FC00F`, and preserve the C# `System.Text.Json` BasicLatin escaping used for compound defaults. Seventeen regression tests cover projection, key/kind selection, flags, nested defaults, ordering, normalization and JSON escaping. Cargo formatting, compilation, runtime tests and C# differential validation remain pending in this authoring environment.


Batch 037 ports `ModFileIndex.ScopedMembers.ResolveScopedMemberTypes` into `scoped_member_type_resolution.rs` as an explicit-input engine function. It resolves default-member types in the C# precedence order: same-mod field, accumulated scoped-field map, a unique agreed field type, then an unambiguous inherited field through the agreed class-parent chain. Parent facts are combined from compiled dependency metadata, loose dependency metadata and scoped type-parent facts; conflicting parent mappings and conflicting field types remain unresolved. The resolver preserves pre-existing resolved values when no new fact is available and terminates safely on inheritance cycles. Thirteen regression tests cover precedence, case-insensitive keys, ambiguity, inherited lookup across both dependency sources, cycle handling, preserved values and invalid keys. Cargo formatting, compilation, runtime tests and C# differential validation remain pending in this authoring environment.


Batch 038 ports `ScriptSymbolCache.cs`: schema-5 source identities use SHA-256 plus the parser fingerprint; symbol-only and full dependency indexes have separate cache identities; duplicate symbols and dependency metadata are normalized before integrity hashing; scoped members and dependency records retain the C# PascalCase/numeric-enum JSON shape; corrupt entries become misses; concurrent requests for one identity share a parse; source changes during parsing trigger one retry; and writes use flushed temporary files with rename replacement. Twenty regression tests are authored. Rust formatting, compilation, runtime tests and a fresh C# cache differential run remain pending because the authoring environment has no Rust or .NET toolchain.


Batch 039 ports `RsBlobSymbolReader.cs` as a dedicated declaration-only `.rsblob` parser. It preserves the version-1 header and string-table layout, strict UTF-8/UTF-16 decoding, compressed signed/unsigned values, bounded counts/strings/default depth, and the C# definition/import section order. It indexes enum/struct/class members, state scopes, function provider/external flags, nested defaults, added fields and type/function/base-class requirements; function bytecode is skipped rather than decompiled. `RsBlobSymbolReader::read_cached` connects the reader to the schema-5 cache from Batch 038. Twenty-seven regression tests are authored, and the C#/Rust differential harness now compares a deterministic 509-byte fixture and serialized symbol/dependency index. Rust formatting, compilation, runtime tests and C# differential execution remain pending because the authoring environment has no Rust or .NET toolchain.


Batch 040 ports `WitcherScriptSymbolReader.cs` using the same token-scan strategy rather than requiring every source file to parse as a complete compilation unit. It decodes strict UTF-8/UTF-16 BOM variants, discovers class/state scopes and function/event declarations, classifies wrap/replace/add annotations, fingerprints ordinary definitions, and optionally collects declared types and inheritance parents. Field/default fragments are parsed through `wscompiler_core::Parser` and projected with `ScopedScriptMember::from_class`; parser failures become per-file warnings, while malformed `@addField` fragments are consumed without warnings as in the C# reader. Vanilla-equivalence checks compare function fingerprints and scoped-member fingerprints with inherited type information. Merge-equivalence tokenization ignores comments/whitespace and groups compound operators. Twenty-eight regression tests are authored, and the C#/Rust differential harness compares a representative loose-source fixture including classes, inheritance, state scopes, fields, defaults and annotation kinds. Rust formatting, compilation, runtime tests and C# differential execution remain pending because the authoring environment has no Rust or .NET toolchain.


Batch 041 ports `ModFileIndex.ScriptSources.cs` as a cross-platform, UI-independent input-selection module. It classifies `.ws` and `.rsblob` paths case-insensitively, identifies only an immediate `content/precompiled.rsblob`, and suppresses loose scripts whose nearest `content` directory (or exact `content/scripts` parent) is represented by that compiled blob. Path comparisons use absolute lexical normalization without filesystem access or symlink resolution; returned paths preserve original spelling and order. Windows drive, drive-relative, root-relative and UNC path forms are handled explicitly. Twenty-five regression tests cover suppression scope, nested/nearest content selection, case folding, relative/dot-segment normalization and Windows path forms. The C#/Rust differential harness now compares the selected script/blob lists over a generated multi-mod directory fixture. Cargo formatting, compilation, runtime tests and the .NET differential run remain pending because the authoring environment has no Rust or .NET toolchain.


Batch 042 ports `PrecompiledConflictAnalysis.cs` as an explicit-input engine analysis. It preserves source de-duplication (compiled definition before loose definition), the distinction between enabled and conflict-retained sources, unknown load-order handling, Mod.io classification, execution-order winner selection, blocked loose/blob wrappers, compatible compiled wrappers, bypassed loose changes, multiple-compiled-source detection and the C# fallback descriptions. The Rust API uses source indices rather than object references and reuses `BlobModLoadSetting`, `ScriptSymbolKind` and `wscompiler_core::mod_order::execution_order`. Twenty-four regression tests cover source selection, known/unknown/disabled states, external sources, duplicate settings, priority winners/ties, wrapper compatibility/blocking and descriptions. The C#/Rust differential harness now compares a deterministic five-source scenario. Cargo formatting, compilation, runtime tests and .NET differential execution remain pending because the authoring environment has no Rust or .NET toolchain.


Batch 043 ports `EnumConflictAnalysis.cs` as an explicit-input engine module. It reproduces baseline-aware enum member allocation (including the `int.MaxValue` auto-value sentinel), source filtering by compiled enum metadata and disabled settings, same-number/different-name collision detection, the `Enums\` report-path rule, game-alphabetical source ordering and the full English fallback report text. The module reuses the compiled enum definition/member records and `BlobModLoadSetting` from earlier batches. Twenty regression tests cover automatic value allocation, explicit-value reservation, case-sensitive enum names, source eligibility, disabled/unknown settings, collision rules, current-load-order fallback, report gating and report formatting. The C#/Rust differential harness compares allocated enum additions, filtered sources, report eligibility and complete report text, and builds the C# engine with `EnableRsBlobSemanticAnalysis=true` so semantic-analysis conditional code is included. Cargo formatting, compilation, runtime tests and .NET differential execution remain pending because the authoring environment has no Rust or .NET toolchain.


Batch 044 ports `ModFileCategory.cs` and `Categories.cs` as shared engine metadata. It preserves category order indices, display-name and tooltip fallbacks, supported/bundled flags, the semantic-analysis `PrecompiledScript` category text, and the reference-identity rule used by `UsesDlcRuntimeOrder`. Rust categories retain the `Categories` localization context and expose accessors that invoke a caller-provided translator on each read; custom categories created with `ModFileCategory::new` keep their supplied strings unlocalized. Eight regression tests cover category metadata, localization callbacks, custom categories and DLC-order identity. The C#/Rust differential harness compares all eight category records against the semantic-analysis C# build. Cargo formatting, compilation, runtime tests and .NET differential execution remain pending because the authoring environment has no Rust or .NET toolchain.


Batch 045 begins the `ModFile.cs` integration port. It implements extension classification (`IsScript`, `IsXml`, `IsBundle`, `IsRsBlob`, `IsTextFile`), precompiled semantic-symbol directory classification and `GetModNameFromPath`. The path helper preserves the C# starts-with/substr semantics for Windows paths, returns the merged-bundle-content owner for paths outside the Mods directory, and adds Unix separator support for the Linux port. It also counts UTF-16 units when matching the C# directory-prefix offset, so non-ASCII Mods paths retain the original substring behavior. Twelve regression tests cover suffixes, symbol directories, Windows/Unix paths, case-insensitive matching, malformed paths and the original prefix behavior. The C#/Rust differential harness compares classifications and mod-name extraction against `ModFile.cs`. The `ModFile` source remains partial: category selection, vanilla/mod file resolution, bundle ownership, semantic conflict aggregation and display behavior are not yet ported. Cargo formatting, compilation, runtime tests and .NET differential execution remain pending because the authoring environment has no Rust or .NET toolchain.


Batch 046 extends the partial `ModFile.cs` counterpart with category selection, bundle ownership lookup, source-path precedence, mod-file path resolution and vanilla-file resolution. It preserves external Mod.io source directories, source-specific bundle names, base-game script precedence and official-DLC loose-script fallback. Twenty-four unit tests and a C#/Rust differential mode are authored; runtime validation remains pending.


Batch 047 ports the load-order-aware conflict decision and display-source selection portion of `ModFile.cs`. The new `mod_file_conflict_analysis.rs` preserves ordinary participating-source filtering (including invalid/unknown load-order retention and external-source identity), compiled-over-loose same-mod de-duplication, scoped field/default typed fingerprints and annotation conflicts, vanilla-equivalent loose-source exclusion, enum numeric-collision integration, compiled priority/body/wrapper overlap and exact conflict-display source selection. XML override suppression is accepted as caller-resolved input flags so this module does not duplicate the separate XML policy resolver. Twelve regression tests and a C#/Rust `mod-file-conflicts` differential scenario are authored. Cargo formatting, compilation, runtime tests and .NET differential execution remain pending because Rust and .NET toolchains are unavailable in the authoring environment.


Batch 048 ports the non-XML semantic-description branches of `ModFile.GetSemanticConflictDescription` into `mod_file_descriptions.rs` and the report-generation logic from `FileIndex/PrecompiledConflictReport.cs` into `precompiled_conflict_report.rs`. It formats scoped field/default conflicts, groups blocked compiled wrappers and bypassed loose-script changes by winning implementation and merge availability, splits blocked wrappers into Mod.io/conventional runtime groups, emits competing compiled-version reports and points unavailable merges to a visible blocking enum report when possible. Source/file ordering follows the C# game-alphabetical and ordinal tie-break rules; newline sequences follow the host runtime. Merge readiness, preflight guidance and localization are explicit caller-supplied inputs because the live scanner and UI translation service are not yet integrated. Twenty-four regression tests cover semantic-description fallbacks, explicit XML-tooltip requirements, report eligibility, scoped/default text, wrapper grouping, Mod.io recommendations, loose bypass guidance, competing versions, enum references and deterministic ordering. Static verification is provided by `scripts/verify-batch-048.py`; Cargo compilation, runtime tests and C# differential execution remain pending because the authoring environment has no Rust or .NET toolchain.


Batch 049 ports `XmlEquipmentVariantAnalysis.cs` and the supporting XML override record contracts declared in `XmlOverrideConflictAnalyzer.cs`. `xml_equipment_variant_analysis.rs` reproduces DLC-context item keys, case-insensitive parameter/category lookup, vanilla-category seeding, ambiguous category suppression for `@equip_slot` and `on_conflict=replace`, and the three-state `Compete` result (`Some(true)`, `Some(false)`, `None`). Effective-rule filtering preserves the C# later-rule coverage rule, including the empty-list LINQ `All` behavior; item identity matching is ordinal-ignore-case while equipment-template and category-value checks remain case-sensitive. Twenty-three Rust regression tests cover category certainty, vanilla/mod disagreement, rule shadowing, item-set matching, mutually exclusive single-item slots, armor/mask overlap and unknown comparisons. The C#/Rust differential harness adds `xml-equipment-variants` for category projection and six representative competition cases. Resource-level XML parsing is added as a partial port in Batch 052; bundle extraction, declaration aggregation, full `XmlOverrideConflictAnalyzer`, XML tooltip formatting and live `ModFileIndex` integration remain pending. `XmlDefinitionOrderDiagnostics` is ported in Batch 050 and shared XML load-order policy resolution is partially ported in Batch 051. Static verification is provided by `scripts/verify-batch-049.py`; Cargo formatting/build/tests and C# differential execution remain unrun because this authoring environment has no Rust or .NET toolchain.


Batch 050 ports `XmlDefinitionOrderDiagnostics.cs`. `xml_definition_order_diagnostics.rs` creates synthetic inputs only for exactly two case-insensitively distinct source mods with one declaration each and one `default` plus one `extend` policy; it preserves the C# source/group order, metadata projection, item-key comparer and mode case sensitivity. Its resolver reproduces the XML item-parameter policy branch needed by these generated inputs, including unknown/external-state rejection, disabled-default detection, runtime-name ambiguity, DLC registration order and the `ExtensionBeforeDefault` versus `Extended` result. Formatting groups warnings by outcome and exact source-name tuple, sorts groups/items with ordinal-ignore-case semantics, deduplicates item identities, normalizes line endings and accepts the application localization callback. Twenty-five Rust regression tests and a C#/Rust differential mode cover input filtering, metadata, normal/disabled/unknown/external load states, ordering, case-sensitive report-group keys and grouped output. Static verification is provided by `scripts/verify-batch-050.py`; Cargo formatting/build/tests and C# differential execution remain unrun in this environment.


Batch 054 adds `xml_override_analysis.rs`, the cross-mod conflict-row construction from `XmlOverrideConflictAnalyzer.Analyze` and `AnalyzeVariants`. It groups definition identities and source mods using ordinal-ignore-case semantics, aggregates declarations before comparison, emits whole-definition conflicts for cards/replace-mode sources, compares differing parameter values ordinally, handles item/item_extension variants as one item target, records pairwise item-list/equipment-rule/extension-over-item competitions, filters non-competing item_extension sources, and applies the stable display-path sort. Twenty-six Rust regression tests cover parameter and whole-definition conflicts, per-source aggregation, case behavior, variant-list comparisons, extension-over-item interactions, uncertain equipment conditions, single-slot non-competition, replacement suppression and ordering. The C#/Rust `xml-override-analysis` differential mode compares complete conflict projections including source metadata and variant pairs. Static verification is provided by `scripts/verify-batch-054.py`; Cargo and .NET runtime/differential execution remain unrun because those toolchains are unavailable in the authoring environment.


Batch 058 ports `ToolJobContext`, `ProcessContracts` and `BundleResourceContracts` into `tool_job.rs`, `process_contracts.rs` and `bundle_resource_tool.rs`. It creates isolated temp/home/AppData/Java-preferences folders, reproduces the C# environment-variable and Java option rules, validates output paths against the job root, models process output/request/result contracts and adds the native `RemasteredBundleResourceTool` adapter over Batch 056 extraction, including host-separator translation for nested bundle paths on Linux/macOS. Fifteen Rust regression tests cover job isolation, path containment, output preparation, process result semantics, adapter extraction and cancellation. The vanilla bundle locator is an interface only; `VanillaBundleIndex` and `ProcessRunner` remain pending. Static verification is provided by `scripts/verify-batch-058.py`; Rust and .NET runtime/differential checks remain unrun because the authoring environment has neither toolchain.


Batch 059 ports `Tools/ProcessRunner.cs` into `process_runner.rs`. It starts processes with individually supplied arguments, resolves the default working directory from the executable path, applies case-insensitive environment overrides/removals, configures hidden-window behavior on Windows and a dedicated process group on Unix, and drains stdout/stderr concurrently. The line reader recognizes LF/CRLF/CR, decodes invalid UTF-8 with replacement semantics, appends platform newlines and invokes progress callbacks without allowing callback panics to stop pipe draining. Caller cancellation and request timeouts terminate the process tree (Unix process group / Windows `taskkill /T`) with parent-process fallback, wait up to five seconds for termination and up to two seconds for output pumps, then return typed errors carrying the exit code and partial output. The `ProcessRunnerService` trait supports injected process-runner implementations. Unix process-group termination covers ordinary descendants that inherit the group, not descendants that deliberately detach into another session. Fifteen regression tests cover stream capture, argument boundaries, environment changes, timeout/cancellation, progress callback isolation, line endings, working-directory handling, non-zero exit results, UTF-8 replacement, validation, Windows launch and injectable trait dispatch. Static verification is provided by `scripts/verify-batch-059.py`; Rust and .NET runtime/differential validation remain unrun because the authoring environment has neither toolchain.
