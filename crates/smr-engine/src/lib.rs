//! Cross-platform application engine.
//!
//! The engine is deliberately independent of egui. UI code sends commands and
//! receives snapshots/events; filesystem and merge semantics live here.

use std::path::PathBuf;
use wscompiler_core::{CancellationToken, CompilationResult, Compiler};

pub mod artifacts;
pub mod blob_comparison;
pub mod blob_merge_planning;
pub mod blob_merging;
pub mod compiler_references;
pub mod declaration_catalog;
pub mod merge_dependency_scope;
pub mod merge_plan;
pub mod merge_plan_cache;
pub mod merge_planner;
pub use declaration_catalog::DeclarationCatalog;

pub use artifacts::{ArtifactCacheStats, BlobMergeArtifactCache};
pub use blob_comparison::{
    BlobMergeComparisonContext, BlobMergeComparisonFiles, BlobMergeComparisonFilesError,
    MAXIMUM_COMPARISON_PATH_LENGTH,
};
pub use blob_merge_planning::{
    can_reuse_saved_plan, compiled_function_paths, prepare_minimal_selection,
    script_symbol_function, wrappers_at_or_after_output, WrapperCandidate,
};
pub use blob_merging::{
    prepare as prepare_blob_body_comparisons,
    prepare_with_artifact_cache as prepare_blob_body_comparisons_with_artifact_cache,
    prepare_with_artifact_cache_without_progress as prepare_blob_body_comparisons_with_artifact_cache_without_progress,
    prepare_without_progress as prepare_blob_body_comparisons_without_progress,
    BlobBodyComparisonRequest, BlobPlanningCache, BodyComparisonError, MergeBodyComparison,
    MergeConflict, MergeInputFile, MergeModule, MergeOption, MergePlan,
};
pub use compiler_references::{
    resolve_compiler_references, CompilerReferenceError, CompilerReferenceReadPath,
    CompilerReferenceSource, ResolvedCompilerReferences,
};
pub use merge_plan::{
    item_key as merge_item_key, MergeChoice, MergeEdge, MergeNotice, MergeSourceFile, MergeWrapper,
    PlannedFile,
};
pub use merge_plan_cache::{
    plan_identity as merge_plan_identity, CachedExecutionPlan, MergeDependencyScope,
    MergePlanCache, MergePlanCacheStats, PlanIdentityInputs, SavedBodyComparison,
};
pub use merge_planner::{
    loose_compilation_references, reference_mods, EnumRenumberingError, MergePlanner,
    MergePlannerError,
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

pub const PORTING_PROGRESS: &[PortingProgress] = &[
    PortingProgress {
        area: PortingArea::SharedUtilities,
        state: PortingState::PortedNeedsDifferentialTests,
        summary: "BOM-aware text decoding, blob type names, operator IDs, precedence and mod-order facts",
    },
    PortingProgress {
        area: PortingArea::BlobFormat,
        state: PortingState::PortedNeedsDifferentialTests,
        summary: "rsblob metadata, tables, properties, defaults and functions",
    },
    PortingProgress {
        area: PortingArea::Bytecode,
        state: PortingState::PortedNeedsDifferentialTests,
        summary: "opcode definitions, operand formats and runtime offsets",
    },
    PortingProgress {
        area: PortingArea::CompilerFrontend,
        state: PortingState::PortedNeedsDifferentialTests,
        summary: "UTF-16-compatible lexer, shared AST and recursive-descent parser; C# differential fixtures pending",
    },
    PortingProgress {
        area: PortingArea::CompilerSemantics,
        state: PortingState::PortedNeedsDifferentialTests,
        summary: "RTTI, ordered symbol binding, type resolution, semantic validation, blob-reference extraction and end-to-end compiler preparation; C# differential validation pending",
    },
    PortingProgress {
        area: PortingArea::CompilerCodegen,
        state: PortingState::PortedNeedsDifferentialTests,
        summary: "VM instruction emitter, function/control-flow code generation, method dispatch, rsblob assembly and compile/check CLI are connected; C# differential validation pending",
    },
    PortingProgress {
        area: PortingArea::Decompiler,
        state: PortingState::PortedNeedsDifferentialTests,
        summary: "bytecode expression/body recovery, deterministic source documents, conservative blob recovery and normalized control-flow comparison",
    },
    PortingProgress {
        area: PortingArea::FileIndex,
        state: PortingState::NotStarted,
        summary: "mod scanning, bundles, script symbols and dependency indexes",
    },
    PortingProgress {
        area: PortingArea::LoadOrder,
        state: PortingState::NotStarted,
        summary: "full load-order settings manager, folder sorting and resolution",
    },
    PortingProgress {
        area: PortingArea::XmlAnalysis,
        state: PortingState::NotStarted,
        summary: "XML conflict analysis and coverage diagnostics",
    },
    PortingProgress {
        area: PortingArea::MergePlanning,
        state: PortingState::InProgress,
        summary: "declaration/member conflict planning, explicit choices, wrapper order, typed defaults and recursive loose-caller compile closure; saved-plan validation and full preflight pending",
    },
    PortingProgress {
        area: PortingArea::BlobMerging,
        state: PortingState::InProgress,
        summary: "round-trip-safe compiled method comparison is connected to the Rust compiler/decompiler APIs; blob preflight, conflict resolution and merge execution pending",
    },
    PortingProgress {
        area: PortingArea::Workflows,
        state: PortingState::NotStarted,
        summary: "merge sessions, reconciliation and user-facing operations",
    },
    PortingProgress {
        area: PortingArea::ExternalTools,
        state: PortingState::NotStarted,
        summary: "W3Bundle, WCC, KDiff3, launcher and update integrations",
    },
    PortingProgress {
        area: PortingArea::EguiInterface,
        state: PortingState::InProgress,
        summary: "native egui compiler screen with background execution, cancellation and diagnostics; other feature screens remain unconnected",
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
