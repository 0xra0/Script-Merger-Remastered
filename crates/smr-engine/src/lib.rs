//! Cross-platform application engine.
//!
//! The engine is deliberately independent of egui. UI code sends commands and
//! receives snapshots/events; filesystem and merge semantics live here.

// The port keeps the C# delegate, constructor and error shapes verbatim, which
// leaves some signatures wide and a few error enums carrying full diagnostic
// text. Splitting them would obscure the correspondence with the reference, so
// these style lints are accepted deliberately.
#![allow(
    clippy::too_many_arguments,
    clippy::type_complexity,
    clippy::result_large_err
)]
// Test fixtures build a default value and then set the fields the C# sets, in
// the same order, which reads better than a struct-update literal there.
#![cfg_attr(test, allow(clippy::field_reassign_with_default))]

use std::path::PathBuf;
pub use wscompiler_core::CancellationToken;
use wscompiler_core::{CompilationResult, Compiler};

pub mod app_paths;
pub mod app_settings;
pub mod application_updates;
pub mod artifacts;
pub mod blob_comparison;
pub mod blob_conflict_selection;
pub mod blob_dependency_analysis;
pub mod blob_merge_adoption;
pub mod blob_merge_artifacts;
pub mod blob_merge_builder;
pub mod blob_merge_check_cache;
pub mod blob_merge_history;
pub mod blob_merge_inventory;
pub mod blob_merge_lifecycle;
pub mod blob_merge_planning;
pub mod blob_merge_preflight;
pub mod blob_merge_preflight_scan;
pub mod blob_merge_removal;
pub mod blob_merge_store;
pub mod blob_merge_transaction;
pub mod blob_merge_validation;
pub mod blob_merge_validation_log;
pub mod blob_merge_workflow;
pub mod blob_merge_workspace;
pub mod blob_merging;
pub mod bundle_file;
pub mod bundle_resource_tool;
pub mod bundle_scan;
pub mod bundled_xml_adoption;
pub mod bundled_xml_verification;
pub mod compiled_output_placement;
pub mod compiler_references;
pub mod conflict_search;
pub mod csv_merge_inputs;
pub mod custom_load_order;
pub mod declaration_catalog;
pub mod disabled_script_recovery_scan;
pub mod enum_conflict_analysis;
pub mod file_hash;
pub mod file_merger;
pub mod game_paths;
pub mod game_settings_location;
pub mod game_tools;
pub mod game_xml_reader;
pub mod ignored_conflict_store;
pub mod inspector_launch;
pub mod keyboard_shortcuts;
pub mod live_text;
pub mod load_order;
pub mod loaded_blob_merge;
pub mod merge_build;
pub mod merge_deletion_service;
pub mod merge_dependency_scope;
pub mod merge_inventory;
pub mod merge_inventory_store;
pub mod merge_output_folder;
pub mod merge_plan;
pub mod merge_plan_cache;
pub mod merge_plan_persistence;
pub mod merge_planner;
pub mod merge_reconciler;
pub mod merge_selection;
pub mod mod_file;
pub mod mod_file_categories;
pub mod mod_file_conflict_analysis;
pub mod mod_file_descriptions;
pub mod mod_file_index;
pub mod mod_file_paths;
pub mod mod_file_resolution;
pub mod mod_folder_rename_service;
pub mod mod_io_discovery;
pub mod official_game_content;
pub mod precompiled_conflict_analysis;
pub mod precompiled_conflict_report;
pub mod priority_tradeoff_tooltips;
pub mod process_contracts;
pub mod process_runner;
pub mod recovered_script_store;
pub mod rsblob_symbol_reader;
pub mod scoped_member_type_resolution;
pub mod scoped_script_member;
pub mod script_merge_service;
pub mod script_source_selection;
pub mod script_symbol_cache;
pub mod script_symbols;
pub mod tool_job;
pub mod ui_text;
pub mod vanilla_baseline;
pub mod vanilla_bundle_index;
pub mod vanilla_xml_item_definitions;
pub mod wcc_lite;
pub mod witcher_script_symbol_reader;
pub mod workflow_contracts;
pub mod xml_coverage;
pub mod xml_definition_order_diagnostics;
pub mod xml_equipment_variant_analysis;
pub mod xml_override_aggregation;
pub mod xml_override_analysis;
pub mod xml_override_policy;
pub mod xml_override_reader;
pub mod xml_override_tooltips;

pub use blob_dependency_analysis::{
    analyze_blob_dependencies, format_blob_dependency_report, BlobDependencyAnalysis,
    BlobDependencyEnumDefinition, BlobDependencyEnumMember, BlobDependencyIssue,
    BlobDependencyMetadata, BlobDependencyRequirement, BlobDependencyRequirementKind,
    BlobDependencySource, BlobDependencySymbol, BlobDependencySymbolKind, BlobDependencyTypeParent,
    BlobModLoadSetting, BlobScriptSymbolKind,
};
pub use blob_merge_adoption::{
    BlobMergeAdoption, BlobMergeAdoptionContext, BlobMergeAdoptionError,
};
pub use declaration_catalog::DeclarationCatalog;
pub use enum_conflict_analysis::{
    added_members as calculate_enum_additions, enum_conflict_sources,
    has_report as has_enum_conflict_report, report as build_enum_conflict_report, EnumAddition,
    EnumAdditionError, EnumConflictFile, EnumConflictSource, RsBlobEnumDefinition,
    RsBlobEnumMember,
};
pub use mod_file_categories::{
    all_categories as all_mod_file_categories, category as mod_file_category,
    uses_dlc_runtime_order as category_uses_dlc_runtime_order, CategoryId, ModFileCategory,
};
pub use mod_file_paths::{
    get_mod_name_from_path, is_bundle, is_precompiled_script_symbol, is_rs_blob, is_script,
    is_text_file, is_xml, ModFilePathError, MERGED_BUNDLE_CONTENT,
};
pub use precompiled_conflict_analysis::{
    analyze_precompiled_conflicts, compare_known_order as compare_precompiled_source_order,
    is_mod_io_source as is_precompiled_source_mod_io, PrecompiledConflictAnalysis,
    PrecompiledConflictSource,
};

pub use bundle_resource_tool::{
    BundleResourceTool, BundleResourceToolError, RemasteredBundleResourceTool,
    ToolCancellationToken, VanillaBundleResourceLocator,
};
pub use bundle_scan::{
    BundleListingCache, BundleListingCacheError, BundleListingCacheResult, BundleScanCoordinator,
    BundleScanError, BundleScanRequest, BundleScanResult,
};
pub use process_contracts::{
    ProcessEnvironment, ProcessOutputLine, ProcessOutputStream, ProcessProgressCallback,
    ProcessRunCanceledError, ProcessRunRequest, ProcessRunResult, ProcessRunTimedOutError,
};
pub use process_runner::{ProcessRunner, ProcessRunnerError, ProcessRunnerService};
pub use tool_job::{ToolJobContext, ToolJobContextError};

pub use bundle_file::{
    extract_resource as extract_remastered_bundle_resource,
    list_paths as list_remastered_bundle_paths,
    normalize_resource_path as normalize_bundle_resource_path,
    read_index as read_remastered_bundle_index,
    read_index_from as read_remastered_bundle_index_from,
    read_resources as read_remastered_bundle_resources, BundleFileError, RemasteredBundleEntry,
    RemasteredBundleResource, MAXIMUM_RESOURCE_SIZE,
};

pub use artifacts::{ArtifactCacheStats, BlobMergeArtifactCache};
pub use blob_comparison::{
    BlobMergeComparisonContext, BlobMergeComparisonFiles, BlobMergeComparisonFilesError,
    MAXIMUM_COMPARISON_PATH_LENGTH,
};
pub use blob_conflict_selection::{
    BlobConflictCategory, BlobConflictFile, BlobConflictSelection, BlobConflictSource,
    LinkedBlobMergeGroup,
};
pub use blob_merge_check_cache::{
    BlobMergeCheckCache, BlobMergeCheckCacheStats, BlobMergeCheckValidationContext,
    BlobMergeReadiness, DeferredText, SavedBlobMergeChecks, SavedBlobMergeScope,
    SavedBlobMergeSource,
};
pub use blob_merge_lifecycle::{
    AmbiguousMergeSource, BlobMergeChange, BlobMergeChangeKind, BlobMergeLifecycle,
    BlobMergeLifecycleError, BlobMergeLifecycleState, BlobMergeModLoadSetting, BlobRemovalScope,
    MergeSourceLocations,
};
pub use blob_merge_planning::{
    can_reuse_saved_plan, compiled_function_paths, prepare_minimal_selection,
    script_symbol_function, wrappers_at_or_after_output, WrapperCandidate,
};
pub use blob_merge_preflight::{
    symbol_outputs as blob_merge_symbol_outputs, BlobMergePreflight, BlobMergePreflightRequest,
    PreflightInspection, PreflightSourceState,
};
pub use blob_merging::{
    prepare as prepare_blob_body_comparisons,
    prepare_with_artifact_cache as prepare_blob_body_comparisons_with_artifact_cache,
    prepare_with_artifact_cache_without_progress as prepare_blob_body_comparisons_with_artifact_cache_without_progress,
    prepare_without_progress as prepare_blob_body_comparisons_without_progress,
    BlobBodyComparisonRequest, BlobPlanningCache, BodyComparisonError, MergeBodyComparison,
    MergeConflict, MergeInputFile as BlobComparisonInputFile, MergeModule, MergeOption, MergePlan,
};
pub use compiler_references::{
    resolve_compiler_references, CompilerReferenceError, CompilerReferenceReadPath,
    CompilerReferenceSource, ResolvedCompilerReferences,
};
pub use merge_build::{
    build as build_merge_candidate, describe_vanilla_baseline, hash_bytes as merge_hash_bytes,
    hash_file as merge_hash_file, safe_path as safe_merge_path,
    verify_inputs as verify_merge_inputs, BlobMergeManifest, MergeBuildError, MergeBuildResult,
    MergeBuildStage, MergeInputFile, MergeOutputFile, VanillaBaseline, DEFAULT_COMPILED_NAME,
    DEFAULT_LOOSE_NAME, MANIFEST_SCHEMA,
};
pub use merge_inventory::{
    find_unregistered_merge_outputs, is_path_absence_confirmed, InventoryChangeFlags,
    InventoryFileHash, InventoryMerge, InventoryMergeKind, InventoryXmlError,
    MergeInventorySnapshot, UnregisteredMergeOutput, UnregisteredOutputError,
};
pub use merge_inventory_store::{
    source_hash_file as inventory_source_hash_file, MergeInventoryStore, MergeInventoryStoreError,
};
pub use merge_plan::{
    item_key as merge_item_key, MergeChoice, MergeEdge, MergeNotice, MergeSourceFile, MergeWrapper,
    PlannedFile,
};
pub use merge_plan_cache::{
    plan_identity as merge_plan_identity, CachedExecutionPlan, MergeDependencyScope,
    MergePlanCache, MergePlanCacheStats, PlanIdentityInputs, SavedBodyComparison,
};
pub use merge_plan_persistence::{
    ChangedSourceFacts, CurrentPlanSource, PersistentExecutionPlanCache, PersistentPlanCacheStats,
    PlanCacheValidationContext, SavedExecutionPlan, SavedPlanScope, SavedPlanSource,
    MAXIMUM_SAVED_PLAN_BYTES,
};
pub use merge_planner::{
    loose_compilation_references, reference_mods, EnumRenumberingError, MergePlanner,
    MergePlannerError,
};
pub use mod_file_conflict_analysis::{
    analyze_mod_file_conflicts, ModFileConflictAnalysis, ModFileConflictInput,
    ModFileConflictSource,
};
pub use mod_file_descriptions::{semantic_conflict_description, ModFileDescriptionError};
pub use mod_file_resolution::{
    category_for_path as mod_file_category_for_path, contains_mod as mod_file_contains_mod,
    get_bundle_name as mod_file_bundle_name, is_bundle_content as mod_file_is_bundle_content,
    resolve_mod_file_path, resolve_vanilla_file_path, ModFilePathContext, ModFileResolutionError,
    ModFileSource, BUNDLE_BASE, MOD_SCRIPT_BASE, VANILLA_SCRIPT_BASE,
};
pub use precompiled_conflict_report::{
    format_precompiled_conflict_reports, has_precompiled_conflict_report,
    PrecompiledConflictReportFile,
};
pub use rsblob_symbol_reader::{
    RsBlobSymbol, RsBlobSymbolIndex, RsBlobSymbolReader, RsBlobSymbolReaderError,
};
pub use scoped_member_type_resolution::{resolve_scoped_member_types, ScopedMemberTypeSource};
pub use scoped_script_member::{
    normalize_type as normalize_scoped_member_type, ScopedScriptMember, ScopedScriptMemberError,
};
pub use script_source_selection::{
    is_content_precompiled_blob, select_loose_script_inputs, LooseScriptInputs,
};
pub use script_symbol_cache::{
    RsBlobSymbolCache, RsBlobSymbolCacheResult, ScriptSemanticSymbol, ScriptSymbolCacheError,
    ScriptSymbolParseResult,
};
pub use script_symbols::{
    script_symbol_function_key, script_symbol_key, ScriptSymbolKeyError, ScriptSymbolKind,
};
pub use vanilla_baseline::{
    cached_entry_count as vanilla_baseline_cached_entry_count,
    compact_inputs as compact_vanilla_inputs, matches as matches_vanilla_baseline,
    within as vanilla_path_within,
};
pub use witcher_script_symbol_reader::{
    WitcherScriptFunctionSymbol, WitcherScriptSymbolReadOptions, WitcherScriptSymbolReadResult,
    WitcherScriptSymbolReader, WitcherScriptSymbolReaderError,
};
pub use xml_definition_order_diagnostics::{
    create_xml_definition_order_inputs, format_xml_definition_order_diagnostics,
    format_xml_definition_order_diagnostics_with, resolve_xml_definition_order,
    XmlDefinitionOrderInput, XmlDefinitionOrderLoadSetting, XmlDefinitionOrderOutcome,
    XmlDefinitionOrderResolution, XmlDefinitionOrderSource, XmlDefinitionOrderTooltipInfo,
};
pub use xml_equipment_variant_analysis::{
    compete as xml_equipment_variants_compete, item_categories as xml_item_categories,
    item_key as xml_item_key, XmlEquipmentRule, XmlEquipmentVariants, XmlItemCategories,
    XmlOverrideDefinition, XmlOverrideDefinitionKey, XmlOverrideSource, XmlParameterMap,
};
pub use xml_override_aggregation::{
    aggregate_xml_override_source, aggregate_xml_override_sources, AggregatedXmlOverrideDefinition,
};
pub use xml_override_analysis::{
    analyze_xml_override_definitions, XmlOverrideConflict, XmlOverrideConflictSource,
};
pub use xml_override_policy::{
    compare_xml_override_sources, resolve_xml_override_policy, resolve_xml_variant_competitions,
    XmlVariantCompetition, XmlVariantInteraction, XmlVariantResolution,
};
pub use xml_override_reader::{
    get_mounted_dlc_name as xml_mounted_dlc_name, get_xml_context as xml_override_context,
    read_bundle as read_xml_override_bundle,
    read_bundle_best_effort as read_xml_override_bundle_best_effort,
    read_resources as read_xml_override_resources,
    read_resources_strict as read_xml_override_resources_strict,
    read_xml as read_xml_override_definitions, XmlOverrideBundleReadError, XmlOverrideReadBatch,
    XmlOverrideReadError, XmlOverrideReadIssue, XmlOverrideResource,
};
pub use xml_override_tooltips::{
    describe_xml_override_conflict, describe_xml_override_conflict_with,
    describe_xml_override_priority, describe_xml_override_source,
    describe_xml_override_source_with, describe_xml_variant_priority, XmlOverrideTooltipFile,
    XmlOverrideTooltipInfo, XmlOverrideTooltipSource,
};

pub const PRODUCT_NAME: &str = "Script Merger Remastered";

/// Inputs for a standalone WitcherScript compilation. This request is UI-
/// independent so the egui layer can execute it on a worker thread and poll
/// the shared cancellation token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompilerRequest {
    pub scripts_directory: PathBuf,
    pub vanilla_directory: PathBuf,
    pub references: Vec<PathBuf>,
    pub rtti_path: Option<PathBuf>,
}

impl CompilerRequest {
    pub fn compile(&self, cancellation: &CancellationToken) -> CompilationResult {
        Compiler::compile_directory_with_cancel(
            &self.scripts_directory,
            &self.vanilla_directory,
            &self.references,
            self.rtti_path.as_deref(),
            cancellation,
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortingArea {
    BlobFormat,
    Bytecode,
    SharedUtilities,
    CompilerFrontend,
    CompilerSemantics,
    CompilerCodegen,
    Decompiler,
    FileIndex,
    LoadOrder,
    XmlAnalysis,
    MergePlanning,
    BlobMerging,
    Workflows,
    ExternalTools,
    EguiInterface,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortingState {
    PortedWithUnitTests,
    PortedNeedsDifferentialTests,
    InProgress,
    NotStarted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortingProgress {
    pub area: PortingArea,
    pub state: PortingState,
    pub summary: &'static str,
}

/// The port status of every subsystem. All engine areas are ported, unit
/// tested and differential-validated against the C# reference (batches
/// 001–124); the WinForms-only files have no Rust counterpart by design and
/// are served by the egui shell instead.
pub const PORTING_PROGRESS: &[PortingProgress] = &[
    PortingProgress {
        area: PortingArea::SharedUtilities,
        state: PortingState::PortedWithUnitTests,
        summary: "BOM-aware text decoding, blob type names, operator IDs, precedence, mod-order facts and xxHash32 source hashing",
    },
    PortingProgress {
        area: PortingArea::BlobFormat,
        state: PortingState::PortedWithUnitTests,
        summary: "rsblob metadata, tables, properties, defaults and functions with byte-identical assembly",
    },
    PortingProgress {
        area: PortingArea::Bytecode,
        state: PortingState::PortedWithUnitTests,
        summary: "opcode definitions, operand formats and runtime offsets",
    },
    PortingProgress {
        area: PortingArea::CompilerFrontend,
        state: PortingState::PortedWithUnitTests,
        summary: "UTF-16-compatible lexer, shared AST and recursive-descent parser; diagnostics match the C# reference in content and order",
    },
    PortingProgress {
        area: PortingArea::CompilerSemantics,
        state: PortingState::PortedWithUnitTests,
        summary: "RTTI, ordered symbol binding, type resolution, semantic validation, blob-reference extraction and compiler preparation",
    },
    PortingProgress {
        area: PortingArea::CompilerCodegen,
        state: PortingState::PortedWithUnitTests,
        summary: "VM instruction emitter, code generation, dispatch, rsblob assembly and the compile/check CLI; the full 1524-file vanilla tree compiles to a byte-identical blob",
    },
    PortingProgress {
        area: PortingArea::Decompiler,
        state: PortingState::PortedWithUnitTests,
        summary: "bytecode recovery and deterministic source documents; all 21 installed mod blobs recover byte-identically to the C# reference",
    },
    PortingProgress {
        area: PortingArea::FileIndex,
        state: PortingState::PortedWithUnitTests,
        summary: "full ModFileIndex scan with conventional and Mod.io sources, bundle coordination, semantic symbols, XML definitions, conflict registration and merge-check preparation",
    },
    PortingProgress {
        area: PortingArea::LoadOrder,
        state: PortingState::PortedWithUnitTests,
        summary: "mods.settings parsing and saving, conflict queries, Mod.io precedence and the editor in the shell",
    },
    PortingProgress {
        area: PortingArea::XmlAnalysis,
        state: PortingState::PortedWithUnitTests,
        summary: "XML override conflicts, coverage, tooltips, equipment variants, definition ordering and the POTATO70 bundle reader",
    },
    PortingProgress {
        area: PortingArea::MergePlanning,
        state: PortingState::PortedWithUnitTests,
        summary: "declaration/member planning, choices, wrapper order, typed defaults, compile closure, baseline persistence and the preflight scan",
    },
    PortingProgress {
        area: PortingArea::BlobMerging,
        state: PortingState::PortedWithUnitTests,
        summary: "blob comparison, readiness cache, transactional merges, recovery and adoption, validated end to end against a real installation",
    },
    PortingProgress {
        area: PortingArea::Workflows,
        state: PortingState::PortedWithUnitTests,
        summary: "merge sessions, reconciliation, deletion and folder rename services",
    },
    PortingProgress {
        area: PortingArea::ExternalTools,
        state: PortingState::PortedWithUnitTests,
        summary: "KDiff3, wcc_lite/W3Bundle with terms consent, the game launcher and the application update pipeline",
    },
    PortingProgress {
        area: PortingArea::EguiInterface,
        state: PortingState::PortedWithUnitTests,
        summary: "mods scan, conflicts with search, blob-merge readiness and execution, compiler, tools, settings, shortcuts and localization",
    },
];

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EnginePaths {
    pub game_root: Option<PathBuf>,
    pub mods_root: Option<PathBuf>,
    pub merged_output: Option<PathBuf>,
}

/// Settings abstraction implemented by the platform/application layer.
pub trait SettingsStore: Send + Sync {
    fn get(&self, key: &str) -> Option<String>;
    fn set(&mut self, key: &str, value: String);
    fn save(&self) -> Result<(), String>;
}

/// UI-independent engine errors. Detailed diagnostics are added as each
/// original workflow is ported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
    InvalidPath(String),
    Io(String),
    InvalidData(String),
    Unsupported(String),
    Cancelled,
}

impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidPath(message)
            | Self::Io(message)
            | Self::InvalidData(message)
            | Self::Unsupported(message) => f.write_str(message),
            Self::Cancelled => f.write_str("Operation cancelled."),
        }
    }
}

impl std::error::Error for EngineError {}
