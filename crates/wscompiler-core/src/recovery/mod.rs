//! Bytecode recovery and canonical source reconstruction.
//!
//! The original implementations live in `WSCompiler.Core/Recovery`. These
//! modules are ported independently so recovery can be validated before it is
//! wired into the merge engine.

mod blob_comparison;
mod blob_decompiler;
mod control_flow_comparison;
mod decompiler;
mod default_source;
mod enum_resolver;
mod game_scripts;
mod model;
mod script_writer;
mod source_writer;

pub use blob_comparison::{
    function_contract, function_identity, instructions as normalized_instructions,
    RecoveryCompareError,
};
pub use blob_decompiler::{BlobDecompiler, RecoveryError};
pub use control_flow_comparison::{
    ComparedControlFlow, ControlFlowComparison, ControlFlowComparisonError, ControlFlowContext,
};
pub use decompiler::{decompile_expression, Decompiler, DecompilerError, RecoveredExpression};
pub use default_source::{DefaultSource, DefaultSourceError};
pub use enum_resolver::{EnumMap, EnumResolver, RecoveryEnumError};
pub use game_scripts::{find_game_scripts_folder, load_vanilla_enums};
pub use model::{RecoveredFile, RecoveredModule, RecoveryIssue, RecoveryRequirement};
pub use script_writer::{ScriptDocument, ScriptWriteError, ScriptWriter};
pub use source_writer::{
    format_type as format_source_type, write_expression, write_source, SourceWriteError,
};
