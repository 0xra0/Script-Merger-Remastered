//! Rust port of the shared WitcherScript compiler primitives.
//!
//! The original C# implementation remains in `src/WSCompiler.Core` as the
//! behavioral reference until differential parity is established.

// See the note in `smr-engine`: wide signatures and fixtures that set fields
// after `Default::default()` follow the C# reference closely on purpose.
#![allow(clippy::too_many_arguments, clippy::type_complexity)]
#![cfg_attr(test, allow(clippy::field_reassign_with_default))]

pub mod assembler;
pub mod ast;
pub mod blob_references;
pub mod bytecode;
pub mod codegen;
pub mod compile_problem;
pub mod compiler;
pub mod default_values;
pub mod duplicates;
pub mod emit;
pub mod extensions;
pub mod incomplete_classes;
pub mod lexer;
pub mod mod_order;
pub mod name_collisions;
pub mod operators;
pub mod ordered_map;
pub mod parser;
pub mod precedence;
pub mod recovery;
pub mod rtti;
pub mod script_blob;
pub mod script_type_names;
pub mod symbols;
pub mod tables;
pub mod text_decoding;
pub mod unknown_types;

pub use assembler::{AssembledBlob, Assembler, AssemblyFailure};
pub use blob_references::{
    linked_symbols, linked_symbols_blob, linked_symbols_bytes, read as read_blob_references,
    read_blob as blob_to_source, read_bytes as blob_bytes_to_source, type_ref as blob_type_ref,
    BlobReferenceError,
};
pub use bytecode::{BytecodeError, Instruction, Op};
pub use codegen::FunctionCompileError;
pub use compile_problem::Diagnostic;
pub use compiler::{
    cancel_process, CancellationToken, CompilationReferences, CompilationResult, Compiler,
    PreparationResult, PreparedCompilation,
};
pub use recovery::{
    decompile_expression, Decompiler, DecompilerError, EnumMap, EnumResolver, RecoveredExpression,
    RecoveredFile, RecoveredModule, RecoveryIssue, RecoveryRequirement,
};
pub use recovery::{BlobDecompiler, RecoveryError, ScriptDocument, ScriptWriteError, ScriptWriter};
pub use recovery::{
    ComparedControlFlow, ControlFlowComparison, ControlFlowComparisonError, ControlFlowContext,
};
pub use rtti::{Rtti, RttiClass, RttiEnum};
pub use script_blob::{
    FunctionKind, ScriptBlob, ScriptClass, ScriptDefault, ScriptDefaultNode, ScriptEnum,
    ScriptFunction, ScriptProperty, ScriptStruct,
};
pub use symbols::{
    ClassInfo, CompileException, EnumInfo, FieldInfo, FunctionInfo, ParamInfo, Symbols, Ty, TyKind,
};
pub use tables::{Tables, TypeKind};
