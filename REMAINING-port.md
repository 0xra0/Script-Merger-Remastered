# Remaining C# to Rust port inventory

This inventory is generated from the uploaded source archive. One hundred and fifty-five C# files have source-level Rust counterparts and seventeen components have focused partial Rust counterparts; all require differential validation against the C# reference. The remaining 80 C# files have not yet been ported.

**C# files:** 252
**Ported source files:** 155
**Partial source files:** 17
**Not-yet-ported source files:** 80

| Original C# file | Lines | Status |
|---|---:|---|
| `src/WSCompiler.Cli/CompileOptions.cs` | 82 | Ported in batch 007; differential test pending |
| `src/WSCompiler.Cli/CompilerSettings.cs` | 40 | Ported in batch 007; differential test pending |
| `src/WSCompiler.Cli/Program.cs` | 203 | Ported in batch 011; compile/check/config execution, process cancellation, JSON/console output and transactional file replacement; differential validation pending |
| `src/WSCompiler.Core/BlobReferences.cs` | 145 | Ported in batch 006; differential test pending |
| `src/WSCompiler.Core/Bytecode.cs` | 175 | Ported in batch 001/002; differential test pending |
| `src/WSCompiler.Core/Compilation.cs` | 174 | Ported in batch 011; full preparation-to-assembler pipeline, cancellation and post-assembly diagnostics; differential validation pending |
| `src/WSCompiler.Core/ModOrderFacts.cs` | 96 | Ported in batch 001/002; differential test pending |
| `src/WSCompiler.Core/NameCollisions.cs` | 39 | Ported in batch 005; differential test pending |
| `src/WSCompiler.Core/Operators.cs` | 99 | Ported in batch 001/002; differential test pending |
| `src/WSCompiler.Core/Precedence.cs` | 8 | Ported in batch 001/002; differential test pending |
| `src/WSCompiler.Core/Recovery/BlobComparison.cs` | 72 | Ported in batch 013; normalized symbolic instruction comparison and function contracts; differential validation pending |
| `src/WSCompiler.Core/Recovery/ControlFlowComparison.cs` | 506 | Ported in batch 017; declaration-aware type/enum context, normalized reachable control-flow graphs, jump forwarding, switch chains, expression canonicalization and normalization accounting; differential validation pending |
| `src/WSCompiler.Core/Recovery/Decompiler.cs` | 882 | Ported in batches 014–015; expression reconstruction plus statement extraction, save points, jump indexing, if/else, loops, switch/case/default and body-completeness tracking; differential validation pending |
| `src/WSCompiler.Core/Recovery/DefaultSource.cs` | 102 | Ported in batch 013; inheritance-aware field type lookup and parse/rebuild-verified source defaults; differential validation pending |
| `src/WSCompiler.Core/Recovery/EnumResolver.cs` | 128 | Ported in batch 013; local/vanilla enum resolution and automatic numbering checks; differential validation pending |
| `src/WSCompiler.Core/Recovery/GameScripts.cs` | 26 | Ported in batch 013; game scripts folder discovery and vanilla enum loading; differential validation pending |
| `src/WSCompiler.Core/Recovery/RecoveredModule.cs` | 152 | Ported in batch 016; conservative blob recovery, source reparsing, binary-default attachment, annotation flag restoration and merge-safety issues; differential validation pending |
| `src/WSCompiler.Core/Recovery/ScriptWriter.cs` | 322 | Ported in batch 016; deterministic combined/separate document export, declarations, defaults, annotations and decompiled function bodies; differential validation pending |
| `src/WSCompiler.Core/Recovery/SourceWriter.cs` | 290 | Ported in batch 013; canonical AST-to-source writer; differential validation pending |
| `src/WSCompiler.Core/ScriptBlob.cs` | 324 | Ported in batch 001/002; differential test pending |
| `src/WSCompiler.Core/ScriptTypeNames.cs` | 37 | Ported in batch 001/002; differential test pending |
| `src/WSCompiler.Core/Standalone/Assembler.cs` | 524 | Ported in batch 010; Rust build and C# differential tests pending |
| `src/WSCompiler.Core/Standalone/Ast.cs` | 144 | Ported in batch 001/002; differential test pending |
| `src/WSCompiler.Core/Standalone/CodeGen.cs` | 805 | Ported in batches 008–009; differential test pending |
| `src/WSCompiler.Core/Standalone/CodeGenExpr.cs` | 488 | Ported in batches 008–009; differential test pending |
| `src/WSCompiler.Core/Standalone/CompileProblem.cs` | 3 | Ported in batch 001/002; differential test pending |
| `src/WSCompiler.Core/Standalone/DefaultValues.cs` | 148 | Ported in batch 005; differential test pending |
| `src/WSCompiler.Core/Standalone/Duplicates.cs` | 23 | Ported in batch 005; differential test pending |
| `src/WSCompiler.Core/Standalone/Emit.cs` | 151 | Ported in batch 007; differential test pending |
| `src/WSCompiler.Core/Standalone/Extensions.cs` | 140 | Ported in batch 005; differential test pending |
| `src/WSCompiler.Core/Standalone/IncompleteClasses.cs` | 58 | Ported in batch 005; differential test pending |
| `src/WSCompiler.Core/Standalone/Lexer.cs` | 161 | Ported in batch 001/002; differential test pending |
| `src/WSCompiler.Core/Standalone/Parser.cs` | 846 | Ported in batch 003; differential test pending |
| `src/WSCompiler.Core/Standalone/Rtti.cs` | 160 | Ported in batch 004; differential test pending |
| `src/WSCompiler.Core/Standalone/Symbols.cs` | 526 | Ported in batch 004; differential test pending |
| `src/WSCompiler.Core/Standalone/Tables.cs` | 90 | Ported in batch 004; differential test pending |
| `src/WSCompiler.Core/Standalone/UnknownTypes.cs` | 98 | Ported in batch 004; differential test pending |
| `src/WSCompiler.Core/TextDecoding.cs` | 16 | Ported in batch 001/002; differential test pending |
| `src/WitcherScriptMerger/AppSettings.cs` | 186 | Ported in batch 105; embedded defaults, legacy .config import with key migration and atomic XML saves |
| `src/WitcherScriptMerger/ApplicationEngineHost.cs` | 61 | Not ported |
| `src/WitcherScriptMerger/ControlExtensions.cs` | 242 | Not ported |
| `src/WitcherScriptMerger/Controls/AccentColorSwatch.cs` | 124 | Not ported |
| `src/WitcherScriptMerger/Controls/ConflictSelectionTree.cs` | 236 | Not ported |
| `src/WitcherScriptMerger/Controls/ConflictTree.cs` | 942 | Not ported |
| `src/WitcherScriptMerger/Controls/MergeTree.cs` | 430 | Not ported |
| `src/WitcherScriptMerger/Controls/ModernButton.cs` | 253 | Not ported |
| `src/WitcherScriptMerger/Controls/ModernProgressBar.cs` | 208 | Not ported |
| `src/WitcherScriptMerger/Controls/ModernTextBoxHost.cs` | 200 | Not ported |
| `src/WitcherScriptMerger/Controls/OptionsStackPanel.cs` | 120 | Not ported |
| `src/WitcherScriptMerger/Controls/SMTree.cs` | 528 | Not ported |
| `src/WitcherScriptMerger/Controls/SMTreeSorter.cs` | 72 | Not ported |
| `src/WitcherScriptMerger/Controls/ScanSummaryBar.cs` | 294 | Not ported |
| `src/WitcherScriptMerger/Controls/StyledTreeView.cs` | 567 | Not ported |
| `src/WitcherScriptMerger/Controls/ToolStripRegion.cs` | 17 | Not ported |
| `src/WitcherScriptMerger/Controls/WorkspaceSplitterGrip.cs` | 75 | Not ported |
| `src/WitcherScriptMerger/Forms/ApplicationUpdateForm.cs` | 156 | Not ported |
| `src/WitcherScriptMerger/Forms/BaseForm.cs` | 47 | Not ported |
| `src/WitcherScriptMerger/Forms/BlobMergeFailureForm.cs` | 79 | Not ported |
| `src/WitcherScriptMerger/Forms/DependencyForm.cs` | 424 | Not ported |
| `src/WitcherScriptMerger/Forms/EditedMergeOutputsForm.cs` | 109 | Not ported |
| `src/WitcherScriptMerger/Forms/GameDirectoryConfirmationForm.cs` | 123 | Not ported |
| `src/WitcherScriptMerger/Forms/KeyboardShortcutsForm.cs` | 217 | Not ported |
| `src/WitcherScriptMerger/Forms/LanguagePackDetailsForm.cs` | 115 | Not ported |
| `src/WitcherScriptMerger/Forms/MainForm.ApplicationUpdates.cs` | 189 | Not ported |
| `src/WitcherScriptMerger/Forms/MainForm.BlobMerging.cs` | 108 | Not ported |
| `src/WitcherScriptMerger/Forms/MainForm.BundledXmlAdoption.cs` | 500 | Not ported |
| `src/WitcherScriptMerger/Forms/MainForm.ConflictRefresh.cs` | 97 | Not ported |
| `src/WitcherScriptMerger/Forms/MainForm.ConflictSearch.cs` | 658 | Not ported |
| `src/WitcherScriptMerger/Forms/MainForm.ConflictToolTips.cs` | 231 | Not ported |
| `src/WitcherScriptMerger/Forms/MainForm.Designer.cs` | 379 | Not ported |
| `src/WitcherScriptMerger/Forms/MainForm.DiagnosticFlags.cs` | 167 | Not ported |
| `src/WitcherScriptMerger/Forms/MainForm.IgnoredConflicts.cs` | 279 | Not ported |
| `src/WitcherScriptMerger/Forms/MainForm.Inspection.cs` | 102 | Not ported |
| `src/WitcherScriptMerger/Forms/MainForm.Layout.cs` | 1,089 | Not ported |
| `src/WitcherScriptMerger/Forms/MainForm.LinkedLooseInputs.cs` | 183 | Not ported |
| `src/WitcherScriptMerger/Forms/MainForm.LinkedMerges.cs` | 274 | Not ported |
| `src/WitcherScriptMerger/Forms/MainForm.Localization.cs` | 53 | Not ported |
| `src/WitcherScriptMerger/Forms/MainForm.Menu.cs` | 377 | Not ported |
| `src/WitcherScriptMerger/Forms/MainForm.MergeCompletion.cs` | 53 | Not ported |
| `src/WitcherScriptMerger/Forms/MainForm.MergePrompts.cs` | 63 | Not ported |
| `src/WitcherScriptMerger/Forms/MainForm.MergeReconcileHost.cs` | 126 | Not ported |
| `src/WitcherScriptMerger/Forms/MainForm.MergeSearch.cs` | 231 | Not ported |
| `src/WitcherScriptMerger/Forms/MainForm.MergeSelection.cs` | 122 | Not ported |
| `src/WitcherScriptMerger/Forms/MainForm.MergeWorkflowHost.cs` | 87 | Not ported |
| `src/WitcherScriptMerger/Forms/MainForm.PriorityTradeoffs.cs` | 35 | Not ported |
| `src/WitcherScriptMerger/Forms/MainForm.ScanCaches.cs` | 39 | Not ported |
| `src/WitcherScriptMerger/Forms/MainForm.ScriptProgress.cs` | 36 | Not ported |
| `src/WitcherScriptMerger/Forms/MainForm.Shortcuts.cs` | 129 | Not ported |
| `src/WitcherScriptMerger/Forms/MainForm.Theming.cs` | 92 | Not ported |
| `src/WitcherScriptMerger/Forms/MainForm.UnregisteredMerges.cs` | 71 | Not ported |
| `src/WitcherScriptMerger/Forms/MainForm.cs` | 1,596 | Not ported |
| `src/WitcherScriptMerger/Forms/MergeReportForm.cs` | 381 | Not ported |
| `src/WitcherScriptMerger/Forms/MessageBoxManager.cs` | 220 | Not ported |
| `src/WitcherScriptMerger/Forms/MessageForm.cs` | 124 | Not ported |
| `src/WitcherScriptMerger/Forms/OperationProgressForm.cs` | 97 | Not ported |
| `src/WitcherScriptMerger/Forms/OptionsForm.Localization.cs` | 172 | Not ported |
| `src/WitcherScriptMerger/Forms/OptionsForm.cs` | 812 | Not ported |
| `src/WitcherScriptMerger/Forms/PackReportForm.cs` | 177 | Not ported |
| `src/WitcherScriptMerger/Forms/PermanentIgnoreRulesForm.cs` | 149 | Not ported |
| `src/WitcherScriptMerger/Forms/PriorityPromptForm.cs` | 194 | Not ported |
| `src/WitcherScriptMerger/Forms/ScanIssuesForm.cs` | 206 | Not ported |
| `src/WitcherScriptMerger/Forms/WindowPlacement.cs` | 26 | Not ported |
| `src/WitcherScriptMerger/Inspection/InspectorLauncher.cs` | 76 | Ported in batch 106; context-file launch with GUID naming, failure cleanup and abandoned-context pruning |
| `src/WitcherScriptMerger/KeyboardShortcuts.cs` | 121 | Ported in batch 104; the operation table, validation, all-or-nothing save with rollback and matching (Keys modeled as WinForms values) |
| `src/WitcherScriptMerger/Localization/LiveText.cs` | 186 | Ported in batch 104; the binding registry with the ownership rule, rebinding and refresh; WinForms targets become id+property bindings |
| `src/WitcherScriptMerger/Paths.cs` | 171 | Ported in batch 106; relative-path cutting, directory validations, merged-mod-name prompting and merged path composition |
| `src/WitcherScriptMerger/Program.cs` | 293 | Not ported |
| `src/WitcherScriptMerger/Properties/AssemblyInfo.cs` | 44 | Not ported |
| `src/WitcherScriptMerger/TaskbarProgress.cs` | 71 | Not ported |
| `src/WitcherScriptMerger/Theming/ColorFader.cs` | 212 | Not ported |
| `src/WitcherScriptMerger/Theming/Colors.cs` | 49 | Not ported |
| `src/WitcherScriptMerger/Theming/GraphicsExtensions.cs` | 25 | Not ported |
| `src/WitcherScriptMerger/Theming/MenuRenderer.cs` | 99 | Not ported |
| `src/WitcherScriptMerger/Theming/Theme.cs` | 70 | Not ported |
| `src/WitcherScriptMerger/Theming/ThemeManager.Live.cs` | 120 | Not ported |
| `src/WitcherScriptMerger/Theming/ThemeManager.cs` | 521 | Not ported |
| `src/WitcherScriptMerger/Theming/ThemeUtils.cs` | 64 | Not ported |
| `src/WitcherScriptMerger/Theming/TreeNodeColorFader.cs` | 152 | Not ported |
| `src/WitcherScriptMerger/Theming/UiTypography.cs` | 49 | Not ported |
| `src/WitcherScriptMerger/Tools/GameLauncher.cs` | 94 | Ported in batch 101; Steam URI detection through the launcher configuration and direct launch fallback |
| `src/WitcherScriptMerger/Tools/KDiff3.cs` | 139 | Ported in batch 101; run with equivalent-code shortcut, CSV staging, argument layout and padding restore |
| `src/WitcherScriptMerger/Tools/WccLite.cs` | 232 | Ported in batch 102; bundled-tool resolution, pack/metadata runs with nonempty-output checks and installation validation |
| `src/WitcherScriptMerger/Tools/WccTermsConsent.cs` | 220 | Ported in batch 102; hash-bound consent records with atomic save; the terms form becomes a confirm callback |
| `src/WitcherScriptMerger/Updates/ApplicationRelease.cs` | 112 | Ported in batch 103; version parsing, application-file filtering, release selection and note cleaning |
| `src/WitcherScriptMerger/Updates/ApplicationUpdateChecker.cs` | 124 | Ported in batch 103; weekly checks with attempt recording and once-per-version notification (synchronous) |
| `src/WitcherScriptMerger/Updates/ApplicationUpdateStore.cs` | 85 | Ported in batch 103; validated PascalCase cache with atomic save and save warnings |
| `src/WitcherScriptMerger/Updates/NexusApplicationClient.cs` | 201 | Ported in batch 103; GraphQL response parsing with wrapper detection and the changelogText retry; the HTTP transport is caller-provided |
| `src/WitcherScriptMerger/WinRT/WitcherScriptMergerGenericHelpers/GlobalVtableLookup.cs` | 51 | Not ported |
| `src/WitcherScriptMerger/WinRT/WitcherScriptMergerVtableClasses/WitcherScriptMerger_Forms_MergeReportFormWinRTTypeDetails.cs` | 19 | Not ported |
| `src/WitcherScriptMerger.Engine/BlobMerging/BlobBodyComparisons.cs` | 156 | Ported in batches 018–019; round-trip body verification, all-sides publication and persistent artifact cache integration; full merge-plan orchestration pending |
| `src/WitcherScriptMerger.Engine/BlobMerging/BlobConflictSelection.cs` | 97 | Ported in batch 032; conventional-source eligibility, required blob selection, same-scan validation, pair/connected selection checks and unchanged-source subset filtering; differential validation pending |
| `src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeAdoption.cs` | 121 | Ported in batch 030; recorded ordinary-merge adoption, output guards and owner restoration; differential validation pending |
| `src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeArtifacts.cs` | 242 | Ported in batches 019 and 075; the batch 019 body-comparison artifact store plus the batch 075 process-lifetime generic cache with hit/build counters (memory tier; the C# gzip disk tier is a documented platform difference) |
| `src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeBuilder.cs` | 357 | Ported in batches 019 and 083; full merge input/build orchestration with suppression decisions, reference resolution, unowned-output refusal, reusable-compilation detection and the compilation key |
| `src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeCheckCache.cs` | 426 | Ported in batches 026 and 077; persistent readiness records, per-selection changed-source filtering and the full static helper surface (source identities, placement/scope/inventory fingerprints, scope-source observations, changed-file inspection); C# differential validation pending |
| `src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeComparison.cs` | 98 | Ported in batch 019; conflict labels, source-path mapping, short comparison files and UTF-16 path-limit fallback; external diff process integration pending |
| `src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeHistory.cs` | 310 | Ported in batch 069; the recipe record, adoption decision loading with source matching, per-output source ownership, base/compiled/loose workspace writing and merge-key item resolution |
| `src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeInventory.cs` | 234 | Ported in batch 071; deletion paths, inventory updates for apply/replace with adopted-record restoration, reconciliation, registration checks and full merge restoration |
| `src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeLifecycle.cs` | 159 | Ported in batch 029; non-mutating source/output change detection, removal scopes and recovery messages; transaction-state loading remains external |
| `src/WitcherScriptMerger.Engine/BlobMerging/BlobMergePlanCache.cs` | 252 | Ported in batches 025 and 084; persistent SavedExecutionPlan serialization, saved-plan matching with per-source change inspection and independent-component composition |
| `src/WitcherScriptMerger.Engine/BlobMerging/BlobMergePlanning.cs` | 176 | Ported in batches 020, 078 and 084; compiled-function paths, wrapper discovery, minimal selection, saved-plan reuse with body-comparison re-planning and component composition |
| `src/WitcherScriptMerger.Engine/BlobMerging/BlobMergePreflight.cs` | 885 | Ported in batches 031 and 089; the batch 089 scan orchestrator adds reuse, refresh, persisted scopes, prepare-execution, connected-source planning, output checks, linked groups and reports |
| `src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeRemoval.cs` | 252 | Ported in batches 070 and 086; the ownership graph, removal scoping, linked outputs and the full Run/Restore orchestration with confirm callbacks and workflow-driven rebuilds |
| `src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeStore.cs` | 70 | Ported in batch 064; inventory/journal detection, storage locations, work directories and the preserved BlobMergeState readers |
| `src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeSymbolOutputs.cs` | 52 | Ported in batch 031; complete AST symbol-to-output indexing for classes, fields, nested defaults, functions and enums; differential validation pending |
| `src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeValidation.cs` | 431 | Ported in batch 076; output validation with duplicate/vanilla-enum/missing-parent detection, game-rejected loose syntax (V003–V006) and environment-cached compilation |
| `src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeValidationLog.cs` | 42 | Ported in batch 068; rotation-safe diagnostic log with size caps and UTC timestamps (local-offset rendering is a documented platform difference) |
| `src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeWorkflow.cs` | 434 | Ported in batch 085; the full merge run from conflict decisions through saved-decision carry-over, edited-output preservation, validation and installation |
| `src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeWorkspace.cs` | 993 | Ported in batches 064 and 075; source discovery, the full load pipeline (previous-merge adoption, moved-source reads, load ordering, blob and loose-script reading with parse-failure retention, parallel recovery with the artifact cache, retained adoptions and snapshot verification); workspace `Load` now feeds removal, preflight scanning and merge checks |
| `src/WitcherScriptMerger.Engine/BlobMerging/BlobPlanningCache.cs` | 58 | Ported in batch 020; comparison/attempt snapshot, restore and deterministic snapshot helpers; differential validation pending |
| `src/WitcherScriptMerger.Engine/BlobMerging/CompiledOutputPlacement.cs` | 212 | Ported in batch 070; dependency-ordered folder names, numeric priorities with Mod.io provider guards and shared-folder settings generation |
| `src/WitcherScriptMerger.Engine/BlobMerging/DisabledScriptRecoveryScan.cs` | 89 | Ported in batch 068; owned-copy detection from inventory records and applied transaction state, external-root exclusion, active-copy issues and safe-path validation |
| `src/WitcherScriptMerger.Engine/BlobMerging/LinkedBlobMergeGroup.cs` | 128 | Ported in batch 032; fixed-point linked groups over shared blobs/source files/outputs, stable selection/layout keys, symbol output mapping and vanilla/DLC display paths; differential validation pending |
| `src/WitcherScriptMerger.Engine/BlobMerging/LoadedBlobMerge.cs` | 43 | Ported in batch 068; the loaded merge record with read-path redirection, retained adoptions, guards and planning cache |
| `src/WitcherScriptMerger.Engine/BlobMerging/RecoveredScriptStore.cs` | 173 | Completed in batches 064 and 098; readable exports with ownership metadata, unchanged-export reuse, edited-file preservation, ownership-cache pruning and applied-transaction active-blob resolution via prune_for_inventory |
| `src/WitcherScriptMerger.Engine/Conflicts/ConflictPreparation.cs` | 56 | Ported in batch 080; resolved-merge filtering with a size/write-time keyed source-hash cache |
| `src/WitcherScriptMerger.Engine/Conflicts/ConflictSearch.cs` | 104 | Ported in batch 080; mod-name and file-path search with the case-insensitive backtracking `*`/`?` matcher |
| `src/WitcherScriptMerger.Engine/Conflicts/IgnoredConflictStore.cs` | 256 | Ported in batch 073; fingerprinted temporary ignores, permanent wildcard rules, per-game store files, evaluation with partial refreshes and a load-error guard |
| `src/WitcherScriptMerger.Engine/Extensions.cs` | 43 | Ported in batch 081; case-insensitive string helpers and target-file resolution |
| `src/WitcherScriptMerger.Engine/FileIndex/BlobDependencyAnalyzer.cs` | 271 | Ported in batch 034; conservative unique-provider dependency analysis, loose-source availability, Mod.io/runtime load-order checks and provider-grouped diagnostics; differential validation pending |
| `src/WitcherScriptMerger.Engine/FileIndex/BundleListingCache.cs` | 328 | Ported in batch 057; schema-4 cache, native POTATO70 header/table fingerprint, full-file fallback hash, tool fingerprint, path-list integrity and best-effort atomic persistence; differential validation pending |
| `src/WitcherScriptMerger.Engine/FileIndex/BundleScanCoordinator.cs` | 83 | Ported in batch 057; bounded parallel listing, per-bundle cache reuse, request-order results, concurrent progress callbacks and missing-bundle failure; differential validation pending |
| `src/WitcherScriptMerger.Engine/FileIndex/Categories.cs` | 74 | Ported in batch 044; semantic-build category instances, order indices, localization fallbacks, support/bundled flags and DLC runtime-order identity |
| `src/WitcherScriptMerger.Engine/FileIndex/ConflictScanProgress.cs` | 3 | Ported in batch 104; the phase/action progress record |
| `src/WitcherScriptMerger.Engine/FileIndex/EnumConflictAnalysis.cs` | 80 | Ported in batch 043; baseline-aware automatic enum values, compiled-source filtering, same-number/different-name collision detection, disabled-setting rules and sorted conflict reports; differential validation pending |
| `src/WitcherScriptMerger.Engine/FileIndex/GameplayItemXml.cs` | 242 | Ported in batches 052 and 092; the repeated-`stackable` retention scan with encoding validation |
| `src/WitcherScriptMerger.Engine/FileIndex/ModFile.cs` | 463 | Completed in batches 045–048; path classification, category selection, resolution, conflict aggregation, semantic descriptions, precompiled conflict reports, ToString and XML override tooltips; live scanner integration is app-layer |
| `src/WitcherScriptMerger.Engine/FileIndex/ModFileCategory.cs` | 35 | Ported in batch 044; category metadata, custom category construction, dynamic localization callback accessors and display formatting |
| `src/WitcherScriptMerger.Engine/FileIndex/ModFileIndex.ScopedMembers.cs` | 66 | Ported in batch 037; same-mod, indexed, unique and inherited field-type resolution with ambiguity rejection; differential validation pending |
| `src/WitcherScriptMerger.Engine/FileIndex/ModFileIndex.ScriptSources.cs` | 67 | Ported in batch 041; case-insensitive `.ws`/`.rsblob` classification, `content/precompiled.rsblob` suppression, nearest-content fallback and lexical Windows/Unix path handling; differential validation pending |
| `src/WitcherScriptMerger.Engine/FileIndex/ModFileIndex.cs` | 1,200 | Partial in batches 061–063; conventional and Mod.io source discovery, scan planning, bundle coordination, file registration, opaque rsblob conflicts, DLC resource indexing, DLC-bundle XML reading, vanilla item catalog lookup, definition declarations/conflict registration with tooltip context, loose/blob symbol reading, vanilla dependency baseline, scoped-member type resolution and enum additions; merge-check preparation completed in batch 098 with the semantic preflight scan and recovered-script pruning |
| `src/WitcherScriptMerger.Engine/FileIndex/ModIoDiscovery.cs` | 398 | Ported in batch 060; state.json package discovery, repeated `mod` configuration entries, priority reordering with atomic rewrite; differential mode pending |
| `src/WitcherScriptMerger.Engine/FileIndex/PotatoBundleIndexReader.cs` | 201 | Ported in batch 056; POTATO70 signature/header validation, 304/320-byte layout detection, strict UTF-8 paths, duplicate detection and bounded payload-range validation; differential validation pending |
| `src/WitcherScriptMerger.Engine/FileIndex/PrecompiledConflictAnalysis.cs` | 148 | Ported in batch 042; source de-duplication, enablement/unknown-state rules, Mod.io-aware execution order, winning compiled body, blocked/compatible wrappers, bypassed loose changes and conflict descriptions; differential validation pending |
| `src/WitcherScriptMerger.Engine/FileIndex/PrecompiledConflictReport.cs` | 288 | Completed in batches 048 and 110; scoped-member, blocked-wrapper, bypassed-loose and competing-version reports with full UiText catalog localization; merge readiness stays caller-supplied (statics-to-parameters pattern) |
| `src/WitcherScriptMerger.Engine/FileIndex/PriorityTradeoffToolTips.cs` | 206 | Ported in batch 100; bundle-asset trade-off links and wrapper-symbol paragraphs with the C# message set |
| `src/WitcherScriptMerger.Engine/FileIndex/RsBlobSymbolReader.cs` | 559 | Ported in batch 039; strict version-1 `.rsblob` declaration reader, bounded compressed/string parsing, symbol/member extraction, dependencies and schema-5 cache adapter; differential validation pending |
| `src/WitcherScriptMerger.Engine/FileIndex/ScanCaches.cs` | 53 | Ported in batch 080; counted cache-folder clearing with symlink/refuse-point guards |
| `src/WitcherScriptMerger.Engine/FileIndex/ScopedScriptMember.cs` | 154 | Ported in batch 036; field/default projection, canonical member keys, compiler flags, nested defaults, typed fingerprints and C#-compatible JSON escaping; differential validation pending |
| `src/WitcherScriptMerger.Engine/FileIndex/ScriptSymbolCache.cs` | 374 | Ported in batch 038; schema-5 SHA-256 cache, parser/source invalidation, normalized symbol/dependency integrity, atomic persistence and concurrent parse de-duplication; differential validation pending |
| `src/WitcherScriptMerger.Engine/FileIndex/ScriptSymbolKey.cs` | 38 | Ported in batch 035; canonical component validation and percent/backslash/slash escaping; differential validation pending |
| `src/WitcherScriptMerger.Engine/FileIndex/ScriptSymbolKind.cs` | 44 | Ported in batch 035; exact flag values, priority-definition and function-implementation masks; differential validation pending |
| `src/WitcherScriptMerger.Engine/FileIndex/VanillaXmlItemDefinitions.cs` | 175 | Ported in batch 062; token-scanned item tags, BOM/zero-pattern encoding detection, entity-decoded identities, category/equip-slot rules and bundle catalog aggregation; differential mode pending |
| `src/WitcherScriptMerger.Engine/FileIndex/WitcherScriptSymbolReader.cs` | 689 | Ported in batch 040; strict UTF-8/UTF-16 decoding, token-based class/state/function discovery, annotations, scoped field/default extraction, fingerprints and vanilla-equivalence checks; differential validation pending |
| `src/WitcherScriptMerger.Engine/FileIndex/XmlDefinitionOrderDiagnostics.cs` | 98 | Ported in batch 050; exact two-source default/extend input detection, XML policy resolution for definition-order cases, disabled-default and extension-before-default diagnostics, grouped localized reports; runtime differential validation pending |
| `src/WitcherScriptMerger.Engine/FileIndex/XmlEquipmentVariantAnalysis.cs` | 93 | Ported in batch 049; item-category certainty and three-state equipment-rule competition analysis |
| `src/WitcherScriptMerger.Engine/FileIndex/XmlOverrideConflictAnalyzer.cs` | 1,023 | Partial in batches 049, 051–056; XML source/definition contracts, resource-level `ReadXml` parsing, mounted-DLC/context projection, parameter/tag canonicalization, equipment-rule extraction, per-mod `AggregateSource`, cross-mod whole-definition/parameter conflicts, item/equipment-variant competition rows, XML conflict tooltip/priority explanations and `ReadBundle` dispatch; POTATO70 bundle reading/extraction is ported, while full NFKC/legacy-encoding compatibility and live scanner integration remain pending |
| `src/WitcherScriptMerger.Engine/GameContent/GamePaths.cs` | 72 | Ported in batch 074 (completed from the earlier WIP data-model commit); resolved installation folders with on-access resolution and Windows separator joins |
| `src/WitcherScriptMerger.Engine/GameContent/GameSettingsLocation.cs` | 30 | Ported in batch 060; configured path, documents fallback and file-path resolution; differential test pending |
| `src/WitcherScriptMerger.Engine/GameContent/OfficialGameContent.cs` | 213 | Ported in batch 074 (completed from the earlier WIP data-model commit); official content detection with natural content-folder ordering |
| `src/WitcherScriptMerger.Engine/IEngineHost.cs` | 37 | Ported in batch 081; engine-host trait with text merge, bundle packing and metadata generation |
| `src/WitcherScriptMerger.Engine/IEngineSettings.cs` | 8 | Ported in batch 081; settings trait with typed value parsing |
| `src/WitcherScriptMerger.Engine/Inspection/InspectorLaunchContext.cs` | 105 | Ported in batch 099; camelCase context records and the revision hash contract |
| `src/WitcherScriptMerger.Engine/Inspection/InspectorLaunchSnapshot.cs` | 195 | Ported in batch 099; capture with inventory/load-state revisions, mod states and applied blob-merge outputs |
| `src/WitcherScriptMerger.Engine/Inventory/BundledXmlMergeAdoptionService.cs` | 306 | Ported in batch 094; verified adoption with saved-state comparison and record replacement |
| `src/WitcherScriptMerger.Engine/Inventory/FileHash.cs` | 86 | Ported in batch 074 (completed from the earlier WIP data-model commit); the IncludedMod record with scan-time scan state |
| `src/WitcherScriptMerger.Engine/Inventory/FileMerger.cs` | 643 | Ported in batch 091; flat text merges, bundle unpack/merge/pack pipeline and cleanup pruning |
| `src/WitcherScriptMerger.Engine/Inventory/IMergePrompts.cs` | 21 | Ported in batch 081; FileMerger prompt trait with overwrite/continue confirmations and reports |
| `src/WitcherScriptMerger.Engine/Inventory/Merge.cs` | 100 | Ported in batch 079; output-path resolution across script/XML/bundle/precompiled categories, staged-text checks and winning-load-order resolution with folder-rename detection |
| `src/WitcherScriptMerger.Engine/Inventory/MergeInventory.cs` | 224 | Ported in batches 027–028, 079 and 087; XML projection/writer, source-reference lookup/rename, change tracking, output resolution and blocked-bundle-removal checks |
| `src/WitcherScriptMerger.Engine/Inventory/MergeInventoryStore.cs` | 142 | Completed in batches 027–028 and 108; read-error preservation, recoverable temporary/backup XML save, xxHash32 missing-hash backfill and transaction-aware vanilla-baseline compaction |
| `src/WitcherScriptMerger.Engine/Inventory/MergeOutputFolder.cs` | 112 | Ported in batch 079; prefixed-folder rename detection with path-absence confirmation, disabled-output lookup and safe output resolution |
| `src/WitcherScriptMerger.Engine/Inventory/MergeProgressInfo.cs` | 132 | Ported in batch 082; merge progress state with change updates and the phase message rendering |
| `src/WitcherScriptMerger.Engine/Inventory/MergeSelection.cs` | 100 | Ported in batch 082; selection rows over the blob-conflict projection with mergeability, unavailable-source and managed-script checks |
| `src/WitcherScriptMerger.Engine/Inventory/PathAbsence.cs` | 23 | Ported in batch 027; only definite not-found errors confirm absence |
| `src/WitcherScriptMerger.Engine/Inventory/UnregisteredMergeOutputs.cs` | 197 | Ported in batches 027 and 090; removal with metadata rebuild, disabled-original restore and rollback |
| `src/WitcherScriptMerger.Engine/LoadOrder/CustomLoadOrder.cs` | 1,243 | Partial in batches 051, 099 and 107; XML winner policy, pairwise variant resolution, ParseSettings, the conflict-resolution and top-priority queries, Mod.io appending, list editing and the mods.settings save; the FileSystemWatcher/timer refresh and host dialogs remain app-layer |
| `src/WitcherScriptMerger.Engine/LoadOrder/LoadOrderComparer.cs` | 85 | Ported in batch 072; runtime groups, priority and alphabetical comparison with the Mod.io marker |
| `src/WitcherScriptMerger.Engine/LoadOrder/ModLoadSetting.cs` | 37 | Ported in batch 072; the canonical setting record with the Vortex VK value, unknown-state handling and localized summary |
| `src/WitcherScriptMerger.Engine/LoadOrder/XmlOverrideResolution.cs` | 29 | Ported in batch 051; XML override outcomes, winner/source result and pairwise variant-resolution contracts |
| `src/WitcherScriptMerger.Engine/Localization/UiText.BlobMerging.cs` | 168 | Ported in batch 095; the code-declared BlobMerge entries |
| `src/WitcherScriptMerger.Engine/Localization/UiText.Csv.cs` | 211 | Ported in batch 095; CSV template export, inspection and the quoting state machine |
| `src/WitcherScriptMerger.Engine/Localization/UiText.Review.cs` | 63 | Ported in batch 095; the code-declared review entries |
| `src/WitcherScriptMerger.Engine/Localization/UiText.cs` | 467 | Ported in batch 095; keys, packs, capture, templates and the embedded catalog |
| `src/WitcherScriptMerger.Engine/Merging/BlobMergeInventoryState.cs` | 151 | Ported in batch 065; inventory-state parsing with document rules, JSON-text state elements, digests excluding state and inventory rebinding (JSON text inside the element instead of the DataContract XML mapping is a documented platform difference) |
| `src/WitcherScriptMerger.Engine/Merging/BlobMergeStorage.cs` | 90 | Ported in batch 065; hash-guarded workspace, adopted-output and recorded cleanup with empty-parent pruning |
| `src/WitcherScriptMerger.Engine/Merging/BlobMergeTransaction.cs` | 880 | Ported in batches 065–066; applied-state records, journal detection, state reading with validation, manifest validation, storage-directory rules, atomic writes, link refusal, output-directory accounting, inspection, edited-output detection, `Apply` with journal-first ordering and full rollback, `Restore`/`RestoreState` with updated-mod detection and approved edited outputs, `RecoverInterrupted` for pending journals, settings section removal and inventory reconciliation; `.update` recovery defers to `BlobMergeUpdate` |
| `src/WitcherScriptMerger.Engine/Merging/BlobMergeUpdate.cs` | 480 | Ported in batch 067; the update journal, `Replace` with desired-change planning, workspace preservation, post-preparation checkpoints and forced rollback, plus `RecoverUpdate` with the allowed-path set, committed detection and partial rollback |
| `src/WitcherScriptMerger.Engine/Merging/DeclarationCatalog.cs` | 485 | Ported in batch 021; RTTI-backed provider lookup, inherited member resolution, native wrapper detection and expression/signature dependency analysis; differential validation pending |
| `src/WitcherScriptMerger.Engine/Merging/EnumMergePolicy.cs` | 55 | Ported in batch 022 as `validate_enum_values`; preserves implicit compiled enum values and returns typed `EnumRenumberingError`; differential validation pending |
| `src/WitcherScriptMerger.Engine/Merging/MergeBuilder.cs` | 216 | Ported in batch 023; verified candidate creation, cached compilation reuse, compiler invocation, input revalidation, output hashing and schema-4 manifest generation; differential validation pending |
| `src/WitcherScriptMerger.Engine/Merging/MergeDefaultValidation.cs` | 75 | Ported in batch 023; source and compiled default preservation verification after candidate generation; differential validation pending |
| `src/WitcherScriptMerger.Engine/Merging/MergeDependencyScope.cs` | 99 | Ported in batch 021; per-file loose/whole-blob graph construction, overlap expansion, external blob edges, unparsed-source fallback and transitive dependency closure; differential validation pending |
| `src/WitcherScriptMerger.Engine/Merging/MergePlan.cs` | 997 | Completed in batches 022 and 089; selected/related loose-file selection, declaration/class/enum/member merging, conflicts and manual choices, wrapper order, output overrides/layout, enum protection, external references, compile closure, recursive loose-caller inclusion, typed retained-default fingerprints and the full preflight orchestration |
| `src/WitcherScriptMerger.Engine/Merging/MergeSourceLocations.cs` | 87 | Ported in batch 029; hash-verified moved-folder discovery, ambiguity rejection, path remapping and journal mapping validation |
| `src/WitcherScriptMerger.Engine/Merging/RecoveredFileLayout.cs` | 42 | Ported in batch 022 as `combine_recovered_files`; owner/compile grouping, safe filenames and deterministic declaration order; differential validation pending |
| `src/WitcherScriptMerger.Engine/Merging/VanillaBaselineStore.cs` | 172 | Ported in batch 024; canonical fingerprint, persisted bounded cache, recoverable cache rebuild, input compaction and installed-file revalidation; differential validation pending |
| `src/WitcherScriptMerger.Engine/Properties/AssemblyInfo.cs` | 46 | Not ported |
| `src/WitcherScriptMerger.Engine/SimLink.cs` | 54 | Ported in batch 081; symbolic-link target resolution through the filesystem (the Windows handle API is a documented platform difference) |
| `src/WitcherScriptMerger.Engine/Tools/BundleResourceContracts.cs` | 32 | Ported in batch 058; native bundle-resource and vanilla-locator traits plus cancellation contract; locator implemented in batch 096 |
| `src/WitcherScriptMerger.Engine/Tools/CsvMergeInputs.cs` | 461 | Ported in batch 097; strict decoding, table alignment with effect-slot move carrying, conflict row recording, staging and padding restore |
| `src/WitcherScriptMerger.Engine/Tools/GameXmlReader.cs` | 102 | Completed in batches 052 and 109; UTF-8/UTF-16 decoding, `UTF8-BOM` alias, DTD prohibition, document-size guard and the repeated-stackable recovery orchestration; exact .NET encoding breadth remains the documented platform limit |
| `src/WitcherScriptMerger.Engine/Tools/Hasher.cs` | 17 | Ported in batch 028 as `inventory_source_hash_file`; legacy source-file hash contract preserved |
| `src/WitcherScriptMerger.Engine/Tools/ProcessContracts.cs` | 119 | Ported in batch 058; process output/request/result contracts, case-insensitive environment updates and timeout/cancellation result wrappers; runtime differential validation pending |
| `src/WitcherScriptMerger.Engine/Tools/ProcessRunner.cs` | 288 | Ported in batch 059; native injectable process runner, concurrent output draining, progress, environment and working-directory handling, timeout/cancellation, process-group/tree termination attempts and partial-output results |
| `src/WitcherScriptMerger.Engine/Tools/RemasteredBundleFile.cs` | 299 | Ported in batches 056 and 058; index/list/read/extract operations, raw/zlib/LZ4 codecs, 512 MiB bounds, output-root containment and native `RemasteredBundleResourceTool` adapter; runtime differential validation pending |
| `src/WitcherScriptMerger.Engine/Tools/ToolJobContext.cs` | 182 | Ported in batch 058; isolated job directories, process environment/Java isolation, case-insensitive output containment and safe output preparation; runtime differential validation pending |
| `src/WitcherScriptMerger.Engine/Tools/VanillaBundleIndex.cs` | 436 | Ported in batch 096; sampled-content fingerprints, cached listing reuse, group discovery and the vanilla locator wiring |
| `src/WitcherScriptMerger.Engine/Tools/xxHash.cs` | 105 | Ported in batch 028; streaming seed-zero xxHash32 and uppercase unpadded hexadecimal formatting |
| `src/WitcherScriptMerger.Engine/Workflows/EditedMergeOutputChoice.cs` | 8 | Ported in batch 081; cancel/backup-and-delete/delete prompt choice |
| `src/WitcherScriptMerger.Engine/Workflows/IMergeReconcileHost.cs` | 46 | Ported in batch 081; reconcile-host trait with deletion confirmations, cleanup prompts and reload hooks |
| `src/WitcherScriptMerger.Engine/Workflows/IMergeWorkflowHost.cs` | 33 | Ported in batch 081; workflow-host trait with prompts, progress reporting and blob removal |
| `src/WitcherScriptMerger.Engine/Workflows/MergeDeletionService.cs` | 257 | Ported in batch 087; blob-first deletion with restored-merge pickup, blocked-bundle handling, repack requests and edited-output backups |
| `src/WitcherScriptMerger.Engine/Workflows/MergeReconcileResult.cs` | 13 | Ported in batch 081; kept/linked/deleted/pruned merge collections with the inventory-changed flag |
| `src/WitcherScriptMerger.Engine/Workflows/MergeReconciler.cs` | 833 | Ported in batch 090; restart passes, prune/source checks, blob-merge removal, lifecycle refresh and unregistered-output cleanup |
| `src/WitcherScriptMerger.Engine/Workflows/MergeSession.cs` | 68 | Ported in batch 081; session state with inventory load/save, scan currency and managed-blob-state detection |
| `src/WitcherScriptMerger.Engine/Workflows/ModFolderRenameService.cs` | 257 | Ported in batch 088; rename with validation, case-only temp rename and full rollback |
| `src/WitcherScriptMerger.Engine/Workflows/ScriptMergeService.cs` | 215 | Ported in batch 088; plan, write refusals, prepare, apply and finish |
| `src/WitcherScriptMerger.Engine/XmlCoverage/BundledXmlMergeVerificationModels.cs` | 265 | Ported in batch 093; request/result models, snapshots and read-locked leases |
| `src/WitcherScriptMerger.Engine/XmlCoverage/BundledXmlMergeVerificationService.cs` | 409 | Ported in batch 093; job-isolated extraction, staged-equality check and diagnostic reports |
| `src/WitcherScriptMerger.Engine/XmlCoverage/XmlCoverageAnalyzer.cs` | 971 | Ported in batch 092; keyed/ordered child comparison, canonicalization and secure loading |
| `src/WitcherScriptMerger.Engine/XmlCoverage/XmlCoverageModels.cs` | 101 | Ported in batch 092; statuses, findings and combined results |

| `src/WitcherScriptMerger.Engine/FileIndex/ModFileIndex.cs` | 1200 | Partial in batches 061-063 and 098; the engine-side scan and merge-check preparation are ported, while live app-layer integration remains pending |
| `src/WitcherScriptMerger.Engine/FileIndex/XmlOverrideConflictAnalyzer.cs` | 1023 | Partial in batches 049, 051–056; XML override contracts, resource parsing, mounted-DLC/context projection, parameter/tag canonicalization, equipment-rule extraction, per-mod declaration aggregation, cross-mod conflict-row analysis, XML tooltip/priority formatting and bundle-to-XML dispatch; POTATO70 bundle reading/extraction is ported, while complete NFKC/legacy-encoding support and live scanner integration remain pending |
| `src/WitcherScriptMerger.Engine/LoadOrder/CustomLoadOrder.cs` | 1243 | Partial in batches 051, 099 and 107; XML policy resolution, ParseSettings and the load-order core operations |
| `src/WitcherScriptMerger/Forms/MainForm.cs` | 1596 | Not ported |
| `src/WitcherScriptMerger/Forms/MainForm.Layout.cs` | 1089 | Not ported |
