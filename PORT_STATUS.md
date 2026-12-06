# Rust port status

**Current batch:** 032 — blob conflict selection and linked conflict grouping
**Branch:** `rust-port-batch-022-local`
**Source baseline:** uploaded Script Merger Remastered archive
**Status:** the WitcherScript compiler has a source-level end-to-end Rust path through parsing, semantic validation, code generation, `.rsblob` assembly, compile/check CLI execution and a native egui compile/check screen. Recovery includes enum resolution, canonical AST writing, normalized blob comparison, method-level bytecode decompilation, deterministic document export and conservative blob recovery. The engine includes round-trip-verified method-body comparison, persistent compressed comparison artifacts, compiler-reference discovery, merge-plan contracts, declaration/member planning, wrapper ordering, candidate generation, input/output hashing, vanilla-baseline persistence, saved-plan persistence and a separate readiness-result cache. Batch 027 adds a read-only projection of the original `MergeInventory.xml`, preserves inventory read errors, ports definite path-absence checks and discovers unregistered outputs only inside validated managed mod roots while skipping filesystem links. Batch 028 adds XmlSerializer-shaped inventory output, preservation of the opaque `BlobMergeState` subtree, collection-category change flags, `MergeInventoryStore` read/save/hash-backfill behavior, recoverable temporary/backup replacement and the original C# xxHash32 source hash. Inventory conflict resolution, transaction-aware vanilla-baseline compaction, live `LoadedBlobMerge` scanner wiring, full preflight orchestration, conflict-choice execution and transactional execution remain incomplete. Compiler, recovery and engine differential validation remains incomplete.

Batch 024 completes the `VanillaBaselineStore` cache lifecycle: deterministic PascalCase JSON entries, bounded cache reads, temporary-file writes with rename-based replacement, recoverable cache failures, compaction of vanilla `.ws` input hashes, recursive installed-file discovery, and re-hashing before a baseline is accepted. A missing or corrupt cache is rebuilt only when the current filesystem still matches the stored fingerprint. The API remains comparison-only and does not authorize writes to vanilla files. Nine regression tests are authored; Cargo and C# differential validation must be run on the user's development machine.

Batch 025 adds the persistent `SavedExecutionPlan` record and Rust-specific plan artifact store. Reuse now has explicit validation for global input hashes, selected settings, scoped inventory, dependency-scope sources, output presence and inspected changes in unselected sources. Changed sources that cannot be inspected and sources with unknown Mod.IO state invalidate the cache. Fifteen regression tests are authored. Batch 026 adds the separate blob-merge readiness cache contract and selection filtering. Twelve regression tests are authored. Both caches still need live scanner integration and C# differential validation.

Batch 027 ports a read-only inventory projection and the non-destructive discovery path from `Inventory/MergeInventory.cs`, `Inventory/MergeInventoryStore.cs`, `Inventory/PathAbsence.cs` and `Inventory/UnregisteredMergeOutputs.cs`. It parses the C# XmlSerializer-shaped inventory records, preserves malformed/unreadable inventory errors, exposes source-reference lookup/rename operations, confirms absence only on definite not-found errors, and scans only configured/known managed mod roots for unregistered `.ws`, `.xml`, `.bundle`, `.rsblob` and `metadata.store` outputs. The scanner refuses traversal paths, rejects linked managed roots and skips linked descendants. The XML writer, hash backfill, conflict-resolution logic and destructive `UnregisteredMergeOutputs.Remove` transaction are not ported. Fourteen regression tests are authored. A duplicate `blob_merge_check_cache` module/export declaration in the Batch 026 snapshot is also removed. Rust compilation and C# differential validation remain pending in this authoring environment.
Batch 028 extends the inventory projection into a persistence layer. `MergeInventorySnapshot::to_xml` writes the C# XmlSerializer element order and IncludedMod attributes, preserves root namespace declarations and carries the opaque `BlobMergeState` subtree unchanged. `MergeInventoryStore` reads without overwriting malformed files, saves through a flushed temporary file with a recoverable `.bak`, and backfills missing `IncludedMod.Hash` values using the exact seed-zero xxHash32 algorithm and uppercase unpadded hexadecimal formatting from `Tools/Hasher.cs` and `Tools/xxHash.cs`. Collection add/remove operations expose the C# script/XML/bundle change flags. Twelve regression tests are authored. Transaction-aware vanilla baseline compaction, conflict resolution and C# differential validation remain pending; Cargo has not been run in this authoring environment.
\n\n## Repository inventory

| C# component | Files | C# lines | Rust status |
|---|---:|---:|---|
| `WSCompiler.Core` | 35 | 7,958 | Blob primitives, lexer/parser, RTTI/symbols, semantic validation, instruction emission, function code generation, `.rsblob` assembly and end-to-end compilation have Rust counterparts; differential validation pending |
| `WSCompiler.Cli` | 3 | 325 | Option parsing, settings, compile/check/config execution, JSON/console results, cancellation and transactional output have Rust counterparts; differential validation pending |
| `WitcherScriptMerger.Engine` | 123 | 28,897 | Round-trip-safe method-body comparison, artifact/reference foundations, dependency scope, partial executable merge planner, cache contracts and read-only inventory/output discovery; inventory mutation, preflight, transaction and remaining workflows pending |
| `WitcherScriptMerger` | 91 | 19,349 | egui shell and WitcherScript compiler screen; remaining operational screens pending |
| **Total** | **252** | **56,529** | **Not complete** |

## Ported implementation (batches 001–032)

**Complete C# source counterparts:** 57 of 252. **Partial counterparts:** 10. **Not yet ported:** 185. `BlobBodyComparisons.cs`, `BlobMergeComparison.cs`, `BlobPlanningCache.cs`, `MergeDependencyScope.cs`, `DeclarationCatalog.cs`, `RecoveredFileLayout.cs`, `EnumMergePolicy.cs`, `MergeBuilder.cs`, `MergeDefaultValidation.cs`, `VanillaBaselineStore.cs`, `PathAbsence.cs`, `MergeSourceLocations.cs`, `BlobMergeLifecycle.cs` and `BlobMergeAdoption.cs` and `BlobMergeSymbolOutputs.cs`, `BlobConflictSelection.cs` and `LinkedBlobMergeGroup.cs` have source-level Rust counterparts. `BlobMergeArtifacts.cs`, `BlobMergeBuilder.cs`, `BlobMergePlanning.cs`, `BlobMergePlanCache.cs`, `BlobMergeCheckCache.cs`, `MergePlan.cs`, `MergeInventory.cs`, `MergeInventoryStore.cs` and `UnregisteredMergeOutputs.cs` and `BlobMergePreflight.cs` have focused partial counterparts. Batches 027–028 add XML parsing and XmlSerializer-shaped writing, opaque BlobMergeState preservation, change tracking, legacy xxHash32 source-hash backfill, recoverable inventory saving, safe unregistered-output discovery and definite path-absence checks. Batch 029 adds moved-source folder resolution, manifest-hash matching, ambiguity detection, lifecycle change classification and output-removal scopes. Batch 030 adds inventory-backed adoption of ordinary script merges, guarded output hashes and restoration of original contributing-mod ownership. Batch 031 adds complete symbol-output indexing and resolved-input preflight checks for selection failures, output ownership/collisions, edited prior compiled outputs and readiness projection. Batch 032 adds the conflict-selection rules and fixed-point linked-conflict grouping, including source filtering, shared-input/output footprints, stable selection/layout keys and Windows-style vanilla/DLC display paths. Full preflight orchestration, live scanner integration, conflict-choice execution and merge transaction orchestration remain outstanding. Differential validation is pending for all Rust ports.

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

`BlobMergePlanCache.cs` now has a Rust saved-plan persistence contract in `merge_plan_persistence.rs`. Planned AST data is serializable, cache payloads are SHA-256 checked and GZip compressed, and plan reuse validates global inputs, settings, scoped inventory, source identities/paths, managed output presence and inspected changed-source facts. The validation API is deliberately fail-closed when changed sources cannot be inspected. It is not yet connected to a full `LoadedBlobMerge` scanner. Fourteen regression tests are authored; runtime and C# differential validation remain pending.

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

Batch 031 ports `BlobMergeSymbolOutputs.Create` as a complete source-level counterpart and adds a focused, resolved-input preflight evaluator from `BlobMergePreflight.cs`. Symbol indexing covers class/type keys, state-machine scopes, scoped fields, nested defaults, class methods, annotated/global functions, annotated fields and enums, including the original component escaping and upper-invariant grouping. Preflight applies the C# selection failure ordering, rejects unknown/Mod.IO selections and failed recoveries, checks compiled placement presence, protects loose output paths against collisions unless a previous blob output or ordinary inventory record owns them, detects edited prior compiled outputs, and projects the resolved plan into `BlobMergeReadiness`. The Rust adapter receives a resolved plan, scanner source states and caller-supplied input fingerprint; it does not yet implement the Windows file index, `LoadedBlobMerge` preparation, connected-source recovery, linked conflict grouping, persisted scope validation or full scanner orchestration. Fifteen regression tests are authored. Cargo and .NET differential validation remain pending.


Batch 032 ports `BlobConflictSelection.cs` and `LinkedBlobMergeGroup.cs` as UI-independent engine counterparts. The scanner supplies a `BlobConflictFile` projection with active source names, a shared scan identity and per-file readiness; selection preserves the conventional `content/precompiled.rsblob` and non-Mod.IO rules, required-priority-blob selection, same-scan multi-file validation, linked-group expansion and unchanged-source retention. `LinkedBlobMergeGroup` implements the C# fixed-point join algorithm over shared blob inputs, source files and output paths, re-inspecting after each join, plus stable selection/layout keys, symbol-specific output mapping, Windows-compatible vanilla/DLC display-path projection and wildcard file matching. The caller must still supply the current load-order/source facts, scan identity, inspection callback and connected dependency closure; the full `LoadedBlobMerge` scanner remains unported. Twenty regression tests are authored. Cargo formatting, compilation, runtime tests and C# differential checks have not been executed in this authoring environment.
