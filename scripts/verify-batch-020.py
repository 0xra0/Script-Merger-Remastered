from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def require(path: str, *needles: str) -> None:
    text = (ROOT / path).read_text(encoding="utf-8")
    missing = [needle for needle in needles if needle not in text]
    if missing:
        raise SystemExit(f"{path}: missing {missing}")


# Pin the original contracts that this batch is implementing in focused slices.
require(
    "src/WitcherScriptMerger.Engine/Merging/MergePlan.cs",
    "public sealed record MergeModule(",
    "public sealed record MergeConflict(",
    "public sealed record MergeChoice(",
    "public sealed record PlannedFile(",
    "public sealed record MergePlan(",
    "public bool NeedsCompilation",
    "CompiledDefinitions",
    "public static string Key( Item item )",
    "private static MergePlan CreateScoped(",
)
require(
    "src/WitcherScriptMerger.Engine/Merging/DeclarationCatalog.cs",
    "public static IEnumerable<string> Declares(",
    "public static IEnumerable<string> Defines(",
    "AnnotationKind.WrapMethod",
)
require(
    "src/WitcherScriptMerger.Engine/Merging/MergeDependencyScope.cs",
    "public sealed record MergeDependencyScope(",
    "public static MergeDependencyScope Create(",
    "DefinedSymbols",
    "UsedSymbols",
)
require(
    "src/WitcherScriptMerger.Engine/BlobMerging/BlobMergePlanning.cs",
    "internal static IReadOnlySet<string> CompiledFunctionPaths(",
    "PrepareMinimalSelection(",
    "WrappersAtOrAfterOutput(",
    "CompareRuntimeOrder",
    "wrapperOrder is not null",
)
require(
    "src/WitcherScriptMerger.Engine/BlobMerging/BlobMergePlanCache.cs",
    "SavedExecutionPlan",
    "internal static MergePlan Get(",
    "private static bool Matches(",
    "bool sharedOutput",
    "bool sharedSource",
    "bool sharedSymbols",
    "loaded.PlanningCache.Restore",
)
require(
    "src/WitcherScriptMerger.Engine/BlobMerging/BlobPlanningCache.cs",
    "internal void Restore(",
    "internal SavedBodyComparison[] SavedComparisons()",
    "internal string[] SavedAttempts()",
)

require(
    "crates/smr-engine/src/declaration_catalog.rs",
    "pub fn defines(",
    "pub fn declares(",
    "AnnotationKind::WrapMethod",
    "unannotated_global_fields_define_unscoped_symbols",
)
require(
    "crates/smr-engine/src/merge_plan.rs",
    "pub struct MergeModule",
    "pub struct MergeConflict",
    "pub struct MergeChoice",
    "pub struct PlannedFile",
    "pub struct MergePlan",
    "pub fn needs_compilation(",
    "pub fn compiled_definitions(",
    "pub fn item_key(",
    "merge_item_keys_keep_annotation_kinds_separate",
)
require(
    "crates/smr-engine/src/blob_merge_planning.rs",
    "pub fn compiled_function_paths(",
    "pub fn wrappers_at_or_after_output(",
    "pub fn prepare_minimal_selection<",
    "pub fn can_reuse_saved_plan(",
    "minimal_selection_replans_until_no_more_wrappers_are_required",
    "failed_recovery_does_not_publish_a_larger_selection",
)
require(
    "crates/smr-engine/src/merge_plan_cache.rs",
    "pub struct MergeDependencyScope",
    "pub struct CachedExecutionPlan",
    "pub struct MergePlanCache",
    "pub fn compose_independent(",
    "pub fn plan_identity(",
    "components_are_independent",
    "cached_plans_with_shared_outputs_cannot_be_composed",
    "cached_plans_with_definition_use_dependencies_cannot_be_composed",
    "plan_identity_sorts_selected_mods_and_choice_keys_deterministically",
)
require(
    "crates/smr-engine/src/blob_merging.rs",
    "pub fn restore(&mut self, saved: &[SavedBodyComparison]",
    "pub fn saved_comparisons(&self)",
    "pub fn saved_attempts(&self)",
    "planning_cache_restores_saved_comparisons_and_attempts",
)
require(
    "crates/smr-engine/src/lib.rs",
    "pub mod declaration_catalog;",
    "pub mod merge_plan;",
    "pub mod blob_merge_planning;",
    "pub mod merge_plan_cache;",
    "MergePlanCache",
    "prepare_minimal_selection",
)

print(
    "Batch 020 static verification passed: merge-plan data contracts, declaration keys, compiled-function paths, monotonic wrapper selection, Rust cache identity and independent-plan composition are represented. The complete MergePlanner::Create loop remains partial; Batch 021 adds dependency-scope construction and Batch 022 adds the executable declaration/member merge-planner core. Persistent saved-plan validation and end-to-end merge execution remain outstanding."
)
