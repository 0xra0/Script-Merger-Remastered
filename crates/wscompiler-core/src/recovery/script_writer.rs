//! Decompiled `.rsblob` document export ported from `Recovery/ScriptWriter.cs`.
//!
//! The output is intentionally stable: document grouping, ordering, tabs,
//! annotation placement, flag comments and line endings are part of the
//! recovery/merge compatibility contract.

use crate::ast::SourceFile;
use crate::recovery::decompiler::Decompiler;
use crate::recovery::default_source::DefaultSource;
use crate::recovery::enum_resolver::EnumResolver;
use crate::script_blob::{
    FunctionKind, ScriptBlob, ScriptClass, ScriptDefault, ScriptDefaultNode, ScriptFunction,
    ScriptProperty, ScriptStruct,
};
use crate::script_type_names::{format_type, TypeNameError};
use std::error::Error;
use std::fmt;

const FUNC_IMPORT: i32 = 0x1;
const FUNC_NATIVE: i32 = 0x200;
const FUNC_FINAL: i32 = 0x10;
const FUNC_EVENT: i32 = 0x20;
const FUNC_LATENT: i32 = 0x40;
const FUNC_ENTRY: i32 = 0x80;
const FUNC_EXEC: i32 = 0x100;
const FUNC_TIMER: i32 = 0x400;
const FUNC_QUEST: i32 = 0x1000;
const FUNC_PRIVATE: i32 = 0x4000;
const FUNC_PROTECTED: i32 = 0x8000;
const FUNC_PUBLIC: i32 = 0x10000;
const FUNC_REPLACE: i32 = 0x40000;
const FUNC_ADD_METHOD: i32 = 0x80000;
const FUNC_WRAP: i32 = 0x100000;
const FUNC_STORY_SCENE: i32 = 0x800;
const FUNC_CLEANUP: i32 = 0x2000;
const FUNC_REWARD: i32 = 0x20000;

const KNOWN_FUNCTION_FLAGS: i32 = FUNC_IMPORT
    | FUNC_NATIVE
    | 0x2
    | FUNC_FINAL
    | FUNC_EVENT
    | FUNC_LATENT
    | FUNC_ENTRY
    | FUNC_EXEC
    | FUNC_TIMER
    | FUNC_QUEST
    | FUNC_PRIVATE
    | FUNC_PROTECTED
    | FUNC_PUBLIC
    | FUNC_REPLACE
    | FUNC_ADD_METHOD
    | FUNC_WRAP
    | FUNC_STORY_SCENE
    | FUNC_CLEANUP
    | FUNC_REWARD;

const VAR_EDITABLE: i32 = 0x1;
const VAR_CONST: i32 = 0x2;
const VAR_INLINED: i32 = 0x4;
const VAR_IMPORT: i32 = 0x4000;
const VAR_SAVED: i32 = 0x8000;
const VAR_PRIVATE: i32 = 0x10000;
const VAR_PROTECTED: i32 = 0x20000;
const PARAM_OUT: i32 = 0x200;
const PARAM_OPTIONAL: i32 = 0x400;
const CLASS_ABSTRACT: i32 = 0x1;
const CLASS_IMPORT: i32 = 0x2;
const CLASS_STATEMACHINE: i32 = 0x400;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptDocument {
    pub path: String,
    pub text: String,
    pub bytecode_size: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptWriteError(pub String);

impl fmt::Display for ScriptWriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl Error for ScriptWriteError {}
impl From<TypeNameError> for ScriptWriteError {
    fn from(value: TypeNameError) -> Self {
        Self(value.to_string())
    }
}
impl From<crate::recovery::default_source::DefaultSourceError> for ScriptWriteError {
    fn from(value: crate::recovery::default_source::DefaultSourceError) -> Self {
        Self(value.to_string())
    }
}

/// Writes one combined document and the individual documents used by recovery.
pub struct ScriptWriter;

impl ScriptWriter {
    pub fn write<'a>(
        blob: &'a ScriptBlob,
        source_label: &str,
        enums: &'a EnumResolver,
        executable_defaults: bool,
        reference_declarations: &[SourceFile],
    ) -> Result<Vec<ScriptDocument>, ScriptWriteError> {
        let mut decompiler = Decompiler::new(blob, enums);
        let defaults = DefaultSource::new(blob, reference_declarations)?;
        let header = header(blob, source_label, enums);
        let mut documents = Vec::new();
        let mut combined = header.clone();

        if !blob.enums.is_empty() || !blob.structs.is_empty() {
            let mut body = String::new();
            for enumeration in &blob.enums {
                write_enum(&mut body, enumeration, enums.is_extension(enumeration));
            }
            for structure in &blob.structs {
                write_struct(&mut body, structure, executable_defaults, &defaults)?;
            }
            add_document(
                &mut documents,
                &mut combined,
                &header,
                "scripts\\types.ws",
                body,
                0,
            );
        }

        let defined: Vec<&str> = blob
            .classes
            .iter()
            .filter(|class| !class.is_state)
            .map(|class| class.name.as_str())
            .collect();
        for class in blob.classes.iter().filter(|class| !class.is_state) {
            let mut body = String::new();
            write_class(
                &mut body,
                class,
                &mut decompiler,
                executable_defaults,
                &defaults,
            )?;
            for state in blob
                .classes
                .iter()
                .filter(|state| state.is_state && state.state_of == class.name)
            {
                write_class(
                    &mut body,
                    state,
                    &mut decompiler,
                    executable_defaults,
                    &defaults,
                )?;
            }
            let bytecode_size = blob
                .classes
                .iter()
                .filter(|candidate| {
                    std::ptr::eq(*candidate, class) || candidate.state_of == class.name
                })
                .map(|candidate| {
                    candidate
                        .functions
                        .iter()
                        .map(|function| function.code.len())
                        .sum::<usize>()
                })
                .sum();
            add_document(
                &mut documents,
                &mut combined,
                &header,
                &format!("scripts\\classes\\{}.ws", class.name),
                body,
                bytecode_size,
            );
        }

        for state in blob
            .classes
            .iter()
            .filter(|class| class.is_state && !defined.contains(&class.state_of.as_str()))
        {
            let mut body = String::new();
            write_class(
                &mut body,
                state,
                &mut decompiler,
                executable_defaults,
                &defaults,
            )?;
            let bytecode_size = state
                .functions
                .iter()
                .map(|function| function.code.len())
                .sum();
            add_document(
                &mut documents,
                &mut combined,
                &header,
                &format!("scripts\\classes\\{}.{}.ws", state.state_of, state.name),
                body,
                bytecode_size,
            );
        }

        // Empty annotation owners target global functions.
        let mut globals: Vec<&ScriptFunction> = Vec::new();
        globals.extend(blob.replaced_globals.iter());
        globals.extend(
            blob.replaced
                .iter()
                .chain(blob.added_methods.iter())
                .chain(blob.wrapped.iter())
                .filter(|function| function.owner.is_empty()),
        );
        globals.extend(blob.globals.iter());
        if !globals.is_empty() {
            let mut body = String::new();
            for function in &globals {
                write_function(&mut body, *function, 0, &mut decompiler, false)?;
            }
            let bytecode_size = globals.iter().map(|function| function.code.len()).sum();
            add_document(
                &mut documents,
                &mut combined,
                &header,
                "scripts\\functions.ws",
                body,
                bytecode_size,
            );
        }

        let mut targets: Vec<String> = Vec::new();
        for owner in blob
            .added_fields
            .iter()
            .map(|field| field.owner.as_str())
            .chain(
                blob.added_methods
                    .iter()
                    .chain(blob.wrapped.iter())
                    .chain(blob.replaced.iter())
                    .map(|function| function.owner.as_str()),
            )
            .filter(|owner| !owner.is_empty())
        {
            if !targets.iter().any(|existing| existing.as_str() == owner) {
                targets.push(owner.to_owned());
            }
        }
        // C# OrderBy(StringComparer.OrdinalIgnoreCase) is stable for equal keys.
        targets.sort_by(|left, right| left.to_ascii_lowercase().cmp(&right.to_ascii_lowercase()));

        for target in targets {
            let mut body = String::new();
            for field in blob
                .added_fields
                .iter()
                .filter(|field| field.owner == target)
            {
                body.push_str(&format!(
                    "@addField({target})\n{}var {} : {};\n\n",
                    var_modifiers(field.flags),
                    field.name,
                    type_name(&field.type_name)?
                ));
            }
            let functions: Vec<&ScriptFunction> = blob
                .added_methods
                .iter()
                .chain(blob.wrapped.iter())
                .chain(blob.replaced.iter())
                .filter(|function| function.owner == target)
                .collect();
            for function in &functions {
                write_function(&mut body, *function, 0, &mut decompiler, false)?;
            }
            let bytecode_size = functions.iter().map(|function| function.code.len()).sum();
            add_document(
                &mut documents,
                &mut combined,
                &header,
                &format!("scripts\\annotations\\{target}.ws"),
                body,
                bytecode_size,
            );
        }

        let all_bytecode_size = blob
            .all_functions()
            .iter()
            .map(|function| function.code.len())
            .sum();
        documents.insert(
            0,
            ScriptDocument {
                path: "scripts\\all.ws".into(),
                text: format!("{}\n", combined.trim_end()),
                bytecode_size: all_bytecode_size,
            },
        );
        Ok(documents)
    }

    /// Convert a blob type-table entry to WitcherScript source syntax.
    pub fn format_type(value: &str) -> Result<String, ScriptWriteError> {
        type_name(value)
    }

    /// Derive the stable display label used in the decompiler header.
    pub fn label(blob_path: &str) -> String {
        let normalized = blob_path.replace('\\', "/");
        let mut parts: Vec<&str> = normalized
            .split('/')
            .filter(|part| !part.is_empty())
            .collect();
        let file = parts.pop().unwrap_or(blob_path);
        let directory = parts.pop().unwrap_or("");
        let owner = if directory.eq_ignore_ascii_case("content") {
            parts.pop().unwrap_or(directory)
        } else {
            directory
        };
        format!("{owner}\\{file}")
    }
}

fn add_document(
    documents: &mut Vec<ScriptDocument>,
    combined: &mut String,
    header: &str,
    path: &str,
    body: String,
    bytecode_size: usize,
) {
    let body = format!("{}\n", body.trim_end());
    documents.push(ScriptDocument {
        path: path.to_owned(),
        text: format!("{header}{body}"),
        bytecode_size,
    });
    combined.push_str(&body);
    combined.push('\n');
}

fn header(blob: &ScriptBlob, source: &str, enums: &EnumResolver) -> String {
    let mut result = format!(
        "// Decompiled from {source} by WSCompiler\n// Compiled with REDkit build {} ({}, {})\n// Comments, formatting and variable initialisers are not kept in compiled scripts.\n",
        blob.build, blob.configuration, blob.platform,
    );
    if !enums.has_game_scripts() {
        result.push_str("// Game scripts were not found next to this file, so some enum values show as numbers.\n");
    }
    result.push('\n');
    result
}

fn write_enum(output: &mut String, enumeration: &crate::script_blob::ScriptEnum, extension: bool) {
    if extension {
        output.push_str("// Adds values to the game's enum of the same name\n");
    }
    output.push_str(&format!("enum {}\n{{\n", enumeration.name));
    for (name, value) in &enumeration.members {
        if *value == i32::MAX {
            output.push_str(&format!("\t{name},\n"));
        } else {
            output.push_str(&format!("\t{name} = {value},\n"));
        }
    }
    output.push_str("}\n\n");
}

fn write_struct(
    output: &mut String,
    structure: &ScriptStruct,
    executable_defaults: bool,
    defaults: &DefaultSource,
) -> Result<(), ScriptWriteError> {
    output.push_str(&format!(
        "{}struct {}\n{{\n",
        if structure.flags & CLASS_IMPORT != 0 {
            "import "
        } else {
            ""
        },
        structure.name
    ));
    for property in &structure.properties {
        write_property(output, property)?;
    }
    write_defaults(
        output,
        &structure.defaults,
        &structure.properties,
        executable_defaults,
        defaults,
        &structure.name,
    );
    output.push_str("}\n\n");
    Ok(())
}

fn write_class<'a>(
    output: &mut String,
    class: &'a ScriptClass,
    decompiler: &mut Decompiler<'a>,
    executable_defaults: bool,
    defaults: &DefaultSource,
) -> Result<(), ScriptWriteError> {
    let mut modifiers = String::new();
    if class.flags & CLASS_IMPORT != 0 {
        modifiers.push_str("import ");
    }
    if class.flags & CLASS_ABSTRACT != 0 {
        modifiers.push_str("abstract ");
    }
    if class.is_state {
        output.push_str(&format!(
            "{modifiers}state {} in {}{}\n{{\n",
            class.name,
            class.state_of,
            if class.base.is_empty() {
                String::new()
            } else {
                format!(" extends {}", class.base)
            }
        ));
    } else {
        if class.flags & CLASS_STATEMACHINE != 0 {
            modifiers.push_str("statemachine ");
        }
        output.push_str(&format!(
            "{modifiers}class {}{}\n{{\n",
            class.name,
            if class.base.is_empty() {
                String::new()
            } else {
                format!(" extends {}", class.base)
            }
        ));
    }

    for property in &class.properties {
        write_property(output, property)?;
    }
    let owner = if class.is_state {
        format!("{}State{}", class.state_of, class.name)
    } else {
        class.name.clone()
    };
    write_defaults(
        output,
        &class.defaults,
        &class.properties,
        executable_defaults,
        defaults,
        &owner,
    );
    if !class.properties.is_empty() || !class.defaults.is_empty() {
        output.push('\n');
    }
    for function in &class.functions {
        write_function(
            output,
            function,
            1,
            decompiler,
            class.flags & CLASS_ABSTRACT != 0,
        )?;
    }
    if output.ends_with("\n\n") {
        output.pop();
    }
    output.push_str("}\n\n");
    Ok(())
}

fn write_defaults(
    output: &mut String,
    defaults_list: &[ScriptDefault],
    properties: &[ScriptProperty],
    executable_defaults: bool,
    source: &DefaultSource,
    owner: &str,
) {
    for default in defaults_list {
        if let Some(expression) = source.try_write(owner, default) {
            output.push_str(&format!("\tdefault {} = {expression};\n", default.property));
            continue;
        }
        if executable_defaults {
            continue;
        }
        let type_name = properties
            .iter()
            .find(|property| property.name == default.property)
            .map(|property| property.type_name.as_str())
            .unwrap_or("");
        if default.children.is_empty() {
            output.push_str(&format!(
                "\tdefault {} = {};\n",
                default.property,
                default_value(type_name, &default.value)
            ));
        } else {
            write_default_children(output, &default.property, type_name, &default.children);
        }
    }
    for property in properties
        .iter()
        .filter(|property| !property.hint.is_empty())
    {
        output.push_str(&format!(
            "\thint {} = {};\n",
            property.name,
            quote(&property.hint, '"')
        ));
    }
}

fn default_value(type_name: &str, value: &str) -> String {
    let element = if type_name.starts_with("array:") {
        type_name.rsplit(',').next().unwrap_or(type_name)
    } else {
        type_name
    };
    match element {
        "String" => quote(value, '"'),
        "CName" => quote(value, '\''),
        _ => value.to_owned(),
    }
}

fn write_default_children(
    output: &mut String,
    path: &str,
    type_name: &str,
    children: &[ScriptDefaultNode],
) {
    if children.iter().all(|child| child.key.is_empty()) {
        output.push_str(&format!(
            "\t// default {path}: {} array value{}\n",
            children.len(),
            if children.len() == 1 { "" } else { "s" }
        ));
        for child in children {
            let value = if child.children.is_empty() {
                default_value(type_name, &child.value)
            } else {
                "{ ... }".to_owned()
            };
            output.push_str(&format!("\t//     {value}\n"));
        }
    } else {
        output.push_str(&format!(
            "\tdefault {path} = {};\n",
            compound_value(children)
        ));
    }
}

fn compound_value(children: &[ScriptDefaultNode]) -> String {
    let structure = children.iter().all(|child| !child.key.is_empty());
    let values = children
        .iter()
        .map(|child| {
            let prefix = if structure {
                format!("{} = ", child.key)
            } else {
                String::new()
            };
            let value = if child.children.is_empty() {
                quote(&child.value, '"')
            } else {
                compound_value(&child.children)
            };
            format!("{prefix}{value}")
        })
        .collect::<Vec<_>>()
        .join(", ");
    if structure {
        format!("({values})")
    } else {
        format!("{{ {values} }}")
    }
}

fn var_modifiers(flags: i32) -> String {
    let mut result = String::new();
    if flags & VAR_IMPORT != 0 {
        result.push_str("import ");
    }
    if flags & VAR_PRIVATE != 0 {
        result.push_str("private ");
    } else if flags & VAR_PROTECTED != 0 {
        result.push_str("protected ");
    }
    if flags & VAR_EDITABLE != 0 {
        result.push_str("editable ");
    }
    if flags & VAR_SAVED != 0 {
        result.push_str("saved ");
    }
    if flags & VAR_CONST != 0 {
        result.push_str("const ");
    }
    if flags & VAR_INLINED != 0 {
        result.push_str("inlined ");
    }
    result
}

fn write_property(output: &mut String, property: &ScriptProperty) -> Result<(), ScriptWriteError> {
    let mut modifiers = var_modifiers(property.flags);
    if property.flags & 0x80000 == 0 {
        output.push_str(&format!(
            "\t{modifiers}var {} : {};\n",
            property.name,
            type_name(&property.type_name)?
        ));
        return Ok(());
    }
    modifiers = modifiers.replace("const ", "");
    let optional = if property.flags & 0x100000 != 0 {
        "optional "
    } else {
        ""
    };
    output.push_str(&format!(
        "\t{modifiers}{optional}autobind {} : {}",
        property.name,
        type_name(&property.type_name)?
    ));
    if let Some(binding) = property.binding.strip_prefix('$') {
        output.push_str(&format!(" = {binding}"));
    } else if !property.binding.is_empty() {
        output.push_str(&format!(" = {}", quote(&property.binding, '"')));
    }
    output.push_str(";\n");
    Ok(())
}

fn write_function<'a>(
    output: &mut String,
    function: &'a ScriptFunction,
    depth: usize,
    decompiler: &mut Decompiler<'a>,
    abstract_owner: bool,
) -> Result<(), ScriptWriteError> {
    let pad = "\t".repeat(depth);
    let annotation = match function.kind {
        FunctionKind::AddMethod => Some(format!("@addMethod({})", function.owner)),
        FunctionKind::Wrap => Some(if function.owner.is_empty() {
            "@wrapMethod".to_owned()
        } else {
            format!("@wrapMethod({})", function.owner)
        }),
        FunctionKind::Replace => Some(if function.owner.is_empty() {
            "@replaceMethod".to_owned()
        } else {
            format!("@replaceMethod({})", function.owner)
        }),
        FunctionKind::ReplaceGlobal => Some("@replaceMethod".to_owned()),
        FunctionKind::Method | FunctionKind::Global => None,
    };
    if let Some(annotation) = annotation {
        output.push_str(&format!("{pad}{annotation}\n"));
    }

    let preserves_modifiers = !matches!(
        function.kind,
        FunctionKind::Wrap | FunctionKind::Replace | FunctionKind::ReplaceGlobal
    );
    let mut modifiers = String::new();
    if preserves_modifiers
        && (function.flags & FUNC_IMPORT != 0
            || function.flags & FUNC_NATIVE != 0 && function.code.is_empty() && !abstract_owner)
    {
        modifiers.push_str("import ");
    }
    if preserves_modifiers && function.flags & FUNC_PRIVATE != 0 {
        modifiers.push_str("private ");
    } else if preserves_modifiers && function.flags & FUNC_PROTECTED != 0 {
        modifiers.push_str("protected ");
    }
    if preserves_modifiers {
        for (flag, text) in [
            (FUNC_FINAL, "final "),
            (FUNC_ENTRY, "entry "),
            (FUNC_LATENT, "latent "),
            (FUNC_EXEC, "exec "),
            (FUNC_QUEST, "quest "),
            (FUNC_TIMER, "timer "),
            (FUNC_STORY_SCENE, "storyscene "),
            (FUNC_CLEANUP, "cleanup "),
            (FUNC_REWARD, "reward "),
        ] {
            if function.flags & flag != 0 {
                modifiers.push_str(text);
            }
        }
    }
    modifiers.push_str(if function.flags & FUNC_EVENT != 0 && preserves_modifiers {
        "event "
    } else {
        "function "
    });

    let mut parameter_text = Vec::with_capacity(function.params.len());
    for parameter in &function.params {
        parameter_text.push(format!(
            "{}{}{} : {}",
            if parameter.flags & PARAM_OUT != 0 {
                "out "
            } else {
                ""
            },
            if parameter.flags & PARAM_OPTIONAL != 0 {
                "optional "
            } else {
                ""
            },
            parameter.name,
            type_name(&parameter.type_name)?,
        ));
    }
    let parameters = parameter_text.join(", ");
    let return_type = if !function.returns.is_empty() && function.flags & FUNC_EVENT == 0 {
        format!(" : {}", type_name(&function.returns[0].type_name)?)
    } else {
        String::new()
    };
    let unknown = function.flags & !KNOWN_FUNCTION_FLAGS;
    let note = if unknown != 0 {
        format!("  // flags 0x{unknown:X}")
    } else {
        String::new()
    };
    output.push_str(&format!(
        "{pad}{modifiers}{}({parameters}){return_type}{note}\n",
        function.name
    ));

    if function.flags & FUNC_IMPORT != 0
        || function.code.is_empty() && function.flags & FUNC_NATIVE != 0
    {
        output.pop();
        output.push_str(";\n\n");
        return Ok(());
    }

    output.push_str(&format!("{pad}{{\n"));
    for local in &function.locals {
        output.push_str(&format!(
            "{pad}\tvar {} : {};\n",
            local.name,
            type_name(&local.type_name)?
        ));
    }
    if !function.locals.is_empty() {
        output.push('\n');
    }

    match decompiler.decompile_body(function, depth + 1) {
        Ok(lines) => {
            for line in lines {
                output.push_str(&line);
                output.push('\n');
            }
        }
        Err(error) => output.push_str(&format!(
            "{pad}\t// This function could not be decompiled: {error}\n"
        )),
    }
    output.push_str(&format!("{pad}}}\n\n"));
    Ok(())
}

fn type_name(value: &str) -> Result<String, ScriptWriteError> {
    Ok(format_type(value)?)
}
fn quote(value: &str, delimiter: char) -> String {
    format!(
        "{delimiter}{}{delimiter}",
        value.replace(delimiter, &format!("\\{delimiter}"))
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script_blob::ScriptEnum;

    fn property(name: &str, type_name: &str, owner: &str) -> ScriptProperty {
        ScriptProperty {
            name: name.into(),
            flags: 0,
            type_name: type_name.into(),
            owner: owner.into(),
            hint: String::new(),
            binding: String::new(),
        }
    }

    #[test]
    fn writes_combined_and_separate_type_and_class_documents() {
        let blob = ScriptBlob {
            build: "test-build".into(),
            configuration: "Release".into(),
            platform: "PC".into(),
            enums: vec![ScriptEnum {
                name: "EState".into(),
                members: vec![("Idle".into(), 0), ("Next".into(), i32::MAX)],
            }],
            classes: vec![ScriptClass {
                name: "CActor".into(),
                base: "CObject".into(),
                state_of: String::new(),
                is_state: false,
                flags: 0,
                properties: vec![property("health", "Int32", "CActor")],
                functions: vec![],
                defaults: vec![],
            }],
            ..ScriptBlob::default()
        };
        let enums = EnumResolver::empty(&blob).unwrap();
        let documents =
            ScriptWriter::write(&blob, "mod\\scripts\\test.rsblob", &enums, true, &[]).unwrap();
        assert_eq!(
            documents
                .iter()
                .map(|document| document.path.as_str())
                .collect::<Vec<_>>(),
            vec![
                "scripts\\all.ws",
                "scripts\\types.ws",
                "scripts\\classes\\CActor.ws"
            ]
        );
        assert!(documents[1].text.contains("enum EState"));
        assert!(documents[2].text.contains("class CActor extends CObject"));
        assert!(documents[2].text.contains("var health : int;"));
        assert!(documents[0]
            .text
            .contains("Compiled with REDkit build test-build (Release, PC)"));
    }

    #[test]
    fn writes_annotations_and_preserves_unknown_function_flags_as_comments() {
        let mut function = ScriptFunction {
            name: "DoThing".into(),
            owner: "CActor".into(),
            flags: 0x400000,
            returns: vec![],
            params: vec![],
            locals: vec![],
            runtime_size: 0,
            code: vec![],
            kind: FunctionKind::AddMethod,
            class: None,
        };
        // An empty body is a valid decompiled function body.
        function.flags &= !FUNC_NATIVE;
        let blob = ScriptBlob {
            added_methods: vec![function],
            ..ScriptBlob::default()
        };
        let enums = EnumResolver::empty(&blob).unwrap();
        let documents = ScriptWriter::write(&blob, "x.rsblob", &enums, true, &[]).unwrap();
        let annotation = documents
            .iter()
            .find(|document| document.path == "scripts\\annotations\\CActor.ws")
            .unwrap();
        assert!(annotation.text.contains("@addMethod(CActor)"));
        assert!(annotation.text.contains("// flags 0x400000"));
    }

    #[test]
    fn label_uses_content_parent_and_windows_separators() {
        assert_eq!(
            ScriptWriter::label("C:\\mods\\content\\foo.rsblob"),
            "mods\\foo.rsblob"
        );
        assert_eq!(
            ScriptWriter::label("/mods/sample/scripts/a.rsblob"),
            "scripts\\a.rsblob"
        );
    }
}
