//! End-to-end `.rsblob` source recovery ported from `Recovery/RecoveredModule.cs`.
//!
//! Recovery is conservative: source is only exposed when every compiled
//! declaration and function can be represented without losing executable
//! semantics. Defaults that have no faithful source form remain attached to the
//! recovered AST as compiled metadata and require the original blob at merge.

use crate::ast::{FunctionDecl, Item, SourceFile, Visibility};
use crate::bytecode::{decode, Op};
use crate::lexer::{tokenize, ScriptSyntaxException};
use crate::parser::Parser;
use crate::recovery::decompiler::{Decompiler, DecompilerError};
use crate::recovery::enum_resolver::{EnumMap, EnumResolver, RecoveryEnumError};
use crate::recovery::model::{RecoveredFile, RecoveredModule, RecoveryIssue, RecoveryRequirement};
use crate::recovery::script_writer::{ScriptWriteError, ScriptWriter};
use crate::script_blob::{BlobError, FunctionKind, ScriptBlob, ScriptFunction};
use crate::symbols::Symbols;
use std::collections::{HashMap, VecDeque};
use std::error::Error;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryError(pub String);

impl fmt::Display for RecoveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl Error for RecoveryError {}
impl From<BlobError> for RecoveryError {
    fn from(value: BlobError) -> Self {
        Self(value.to_string())
    }
}
impl From<RecoveryEnumError> for RecoveryError {
    fn from(value: RecoveryEnumError) -> Self {
        Self(value.to_string())
    }
}
impl From<DecompilerError> for RecoveryError {
    fn from(value: DecompilerError) -> Self {
        Self(value.to_string())
    }
}
impl From<ScriptWriteError> for RecoveryError {
    fn from(value: ScriptWriteError) -> Self {
        Self(value.to_string())
    }
}
impl From<ScriptSyntaxException> for RecoveryError {
    fn from(value: ScriptSyntaxException) -> Self {
        Self(value.to_string())
    }
}

/// Entry point for conservative source recovery from compiled script blobs.
pub struct BlobDecompiler;

impl BlobDecompiler {
    /// Recover a blob using optional reference script sources for vanilla enum
    /// numbering and field type information.
    pub fn recover(
        data: &[u8],
        identity: impl Into<String>,
        reference_scripts: &[String],
    ) -> Result<RecoveredModule, RecoveryError> {
        let mut references = Vec::with_capacity(reference_scripts.len());
        for source in reference_scripts {
            references.push(SourceFile::new(
                "reference",
                Parser::parse_source(source, true)?,
            ));
        }
        let enum_declarations = references
            .iter()
            .flat_map(|file| file.items.iter())
            .filter_map(|item| match item {
                Item::EnumItem(declaration) => Some(declaration.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        let enums = EnumResolver::read_enums(&enum_declarations)?;
        Self::recover_with_enums(data, identity, enums, &references)
    }

    /// Recover using a precomputed vanilla enum map and optional source
    /// declarations. This corresponds to the dictionary-based C# overload.
    pub fn recover_with_enums(
        data: &[u8],
        identity: impl Into<String>,
        reference_enums: EnumMap,
        reference_declarations: &[SourceFile],
    ) -> Result<RecoveredModule, RecoveryError> {
        let identity = identity.into();
        let blob = ScriptBlob::from_bytes(data, identity.clone())?;
        let resolver =
            EnumResolver::new(&blob, reference_enums)?.with_automatic_bindings_required(true);
        let mut issues = Vec::new();
        let mut decoder = Decompiler::new(&blob, &resolver);

        for function in blob.all_functions() {
            if function.code.is_empty() || function.flags & 1 != 0 {
                continue;
            }
            let symbol = format!(
                "{}.{}",
                function.class.as_deref().unwrap_or(function.owner.as_str()),
                function.name
            );
            let result = inspect_function(&blob, &mut decoder, function);
            match result {
                Ok(true) => {}
                Ok(false) => issues.push(RecoveryIssue::new(
                    symbol,
                    RecoveryRequirement::Unsupported,
                    "The function's control flow could not be fully recovered.",
                )),
                Err(error) => issues.push(RecoveryIssue::new(
                    symbol,
                    RecoveryRequirement::Unsupported,
                    error,
                )),
            }
        }

        for declaration in &blob.classes {
            if declaration.flags & !(1 | 2 | 0x400) != 0 {
                issues.push(RecoveryIssue::new(
                    declaration.name.clone(),
                    RecoveryRequirement::Unsupported,
                    "The class contains unsupported declaration flags.",
                ));
            }
        }
        for declaration in &blob.structs {
            if declaration.flags & !2 != 0 {
                issues.push(RecoveryIssue::new(
                    declaration.name.clone(),
                    RecoveryRequirement::Unsupported,
                    "The struct contains unsupported declaration flags.",
                ));
            }
        }
        // ScriptProperty is a reference type in C#. Its List.Contains check is
        // reference identity, so class/struct fields are not treated as added
        // fields merely because their values happen to match one.
        for property in blob
            .classes
            .iter()
            .flat_map(|value| value.properties.iter())
            .chain(
                blob.structs
                    .iter()
                    .flat_map(|value| value.properties.iter()),
            )
        {
            if property.flags & !0x1fc02f != 0 {
                issues.push(RecoveryIssue::new(
                    property.name.clone(),
                    RecoveryRequirement::Unsupported,
                    "The field contains metadata that cannot be faithfully exported.",
                ));
            }
        }
        for property in &blob.added_fields {
            if property.flags & !0x1fc02f != 0
                || property.flags & 0x80000 != 0
                || !property.hint.is_empty()
            {
                issues.push(RecoveryIssue::new(
                    property.name.clone(),
                    RecoveryRequirement::Unsupported,
                    "The field contains metadata that cannot be faithfully exported.",
                ));
            }
        }
        for function in blob.all_functions() {
            if function.flags & !0x1ffff3 != 0 {
                issues.push(RecoveryIssue::new(
                    function.name.clone(),
                    RecoveryRequirement::Unsupported,
                    "The function contains unsupported declaration flags.",
                ));
            }
        }

        let mut files = Vec::new();
        if issues
            .iter()
            .any(|issue| issue.requirement == RecoveryRequirement::Unsupported)
        {
            return Ok(RecoveredModule {
                identity,
                blob,
                files,
                issues,
            });
        }

        // `all.ws` duplicates every separate document and is not an input file.
        let documents =
            ScriptWriter::write(&blob, &identity, &resolver, true, reference_declarations)?;
        for document in documents.into_iter().skip(1) {
            match Parser::parse_source(&document.text, false) {
                Ok(mut declarations) => {
                    for item in &mut declarations {
                        let Item::ClassItem(declaration) = item else {
                            continue;
                        };
                        let compiled_defaults = if declaration.is_struct {
                            blob.structs
                                .iter()
                                .find(|value| value.name == declaration.name)
                                .map(|value| value.defaults.as_slice())
                        } else {
                            let state_of = declaration.state_machine_of.as_deref().unwrap_or("");
                            blob.classes
                                .iter()
                                .find(|value| {
                                    value.name == declaration.name && value.state_of == state_of
                                })
                                .map(|value| value.defaults.as_slice())
                        };
                        let Some(compiled_defaults) = compiled_defaults else {
                            continue;
                        };
                        declaration.binary_defaults = compiled_defaults
                            .iter()
                            .filter(|value| {
                                !declaration
                                    .defaults
                                    .iter()
                                    .any(|source| source.field == value.property)
                            })
                            .cloned()
                            .collect();
                        declaration.requires_binary_defaults =
                            !declaration.binary_defaults.is_empty();
                        if declaration.requires_binary_defaults {
                            issues.push(RecoveryIssue::new(
                                Symbols::class_key(declaration),
                                RecoveryRequirement::CompiledOutput,
                                "These defaults require preserved compiled metadata.",
                            ));
                        }
                    }
                    files.push(RecoveredFile {
                        path: document.path,
                        text: document.text,
                        declarations,
                    });
                }
                Err(error) => issues.push(RecoveryIssue::new(
                    document.path,
                    RecoveryRequirement::Unsupported,
                    error.to_string(),
                )),
            }
        }

        // Match annotations back to compiled declarations and restore flags that
        // source syntax intentionally omits for wrappers/replacements.
        let mut functions: HashMap<(FunctionKind, String, String), VecDeque<ScriptFunction>> =
            HashMap::new();
        for function in blob.all_functions() {
            functions
                .entry((function.kind, function.owner.clone(), function.name.clone()))
                .or_default()
                .push_back((*function).clone());
        }
        for item in files
            .iter_mut()
            .flat_map(|file| file.declarations.iter_mut())
        {
            let Item::FunctionItem(declaration) = item else {
                continue;
            };
            let Some(annotation) = declaration.annotation.as_ref() else {
                continue;
            };
            let owner = annotation.class.clone().unwrap_or_default();
            let kind = match annotation.kind {
                crate::ast::AnnotationKind::AddMethod => FunctionKind::AddMethod,
                crate::ast::AnnotationKind::WrapMethod => FunctionKind::Wrap,
                _ if owner.is_empty() => FunctionKind::ReplaceGlobal,
                _ => FunctionKind::Replace,
            };
            let key = (kind, owner, declaration.name.clone());
            let Some(function) = functions.get_mut(&key).and_then(VecDeque::pop_front) else {
                return Err(RecoveryError(
                    "The recovered annotation has no matching compiled declaration.".into(),
                ));
            };
            restore_function_flags(declaration, function.flags);
        }

        Ok(RecoveredModule {
            identity,
            blob,
            files,
            issues,
        })
    }
}

fn inspect_function<'a>(
    blob: &'a ScriptBlob,
    decoder: &mut Decompiler<'a>,
    function: &'a ScriptFunction,
) -> Result<bool, String> {
    let instructions = decode(&function.code).map_err(|error| error.to_string())?;
    for instruction in &instructions {
        match instruction.op {
            Op::StringConst => check_literal(instruction.text.as_deref().unwrap_or(""), '"')?,
            Op::NameConst => {
                let index = instruction
                    .args
                    .first()
                    .copied()
                    .ok_or_else(|| "A name literal has no name-table index.".to_owned())?;
                let value = usize::try_from(index)
                    .ok()
                    .and_then(|index| blob.names.get(index))
                    .ok_or_else(|| {
                        "A name literal refers outside the blob name table.".to_owned()
                    })?;
                check_literal(value, '\'')?;
            }
            _ => {}
        }
    }
    decoder
        .decompile_body(function, 0)
        .map_err(|error| error.to_string())?;
    Ok(decoder.is_body_complete())
}

/// Reject literals whose value changes when written and parsed again.
fn check_literal(value: &str, delimiter: char) -> Result<(), String> {
    let quoted = quote(value, delimiter);
    let tokens = tokenize(&quoted, false)
        .map_err(|_| "A compiled literal cannot be preserved in source.".to_owned())?;
    if tokens.len() != 2 || tokens.first().map_or(true, |token| token.text != value) {
        return Err("A compiled literal cannot be preserved in source.".into());
    }
    Ok(())
}

fn quote(value: &str, delimiter: char) -> String {
    format!(
        "{delimiter}{}{delimiter}",
        value.replace(delimiter, &format!("\\{delimiter}"))
    )
}

fn restore_function_flags(declaration: &mut FunctionDecl, flags: i32) {
    declaration.compiled_flags = Some(flags);
    let specifiers = &mut declaration.specifiers;
    specifiers.visibility = if flags & 0x4000 != 0 {
        Visibility::Private
    } else if flags & 0x8000 != 0 {
        Visibility::Protected
    } else if flags & 0x10000 != 0 {
        Visibility::Public
    } else {
        Visibility::Default
    };
    specifiers.is_import = flags & 0x1 != 0;
    specifiers.is_final = flags & 0x10 != 0;
    specifiers.is_event = flags & 0x20 != 0;
    specifiers.is_latent = flags & 0x40 != 0;
    specifiers.is_entry = flags & 0x80 != 0;
    specifiers.is_exec = flags & 0x100 != 0;
    specifiers.is_timer = flags & 0x400 != 0;
    specifiers.is_story_scene = flags & 0x800 != 0;
    specifiers.is_quest = flags & 0x1000 != 0;
    specifiers.is_cleanup = flags & 0x2000 != 0;
    specifiers.is_reward = flags & 0x20000 != 0;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assembler::Assembler;

    #[test]
    fn rejects_literals_that_cannot_round_trip() {
        assert!(check_literal("simple", '"').is_ok());
        assert!(check_literal("a/b", '\'').is_err());
    }

    #[test]
    fn recovers_a_valid_empty_compiled_blob() {
        let assembled = Assembler::assemble(&Symbols::default(), &[], Vec::new()).unwrap();
        let recovered = BlobDecompiler::recover(&assembled.bytes, "empty.rsblob", &[]).unwrap();
        assert_eq!(recovered.identity, "empty.rsblob");
        assert!(recovered.files.is_empty());
        assert!(recovered.issues.is_empty());
        assert!(recovered.can_merge());
    }
}
