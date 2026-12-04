//! Canonical compiled-function and instruction comparison, ported from
//! `Recovery/BlobComparison.cs`.

use crate::bytecode::{decode, operand_format, BytecodeError, Op};
use crate::script_blob::{FunctionKind, ScriptBlob, ScriptFunction, ScriptProperty};
use std::error::Error;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryCompareError(pub String);
impl fmt::Display for RecoveryCompareError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl Error for RecoveryCompareError {}
impl From<BytecodeError> for RecoveryCompareError {
    fn from(value: BytecodeError) -> Self {
        Self(value.to_string())
    }
}

/// Stable identity used when comparing function declarations across blobs.
pub fn function_identity(blob: &ScriptBlob, function: &ScriptFunction) -> String {
    let owner = function
        .class
        .as_deref()
        .and_then(|name| blob.classes.iter().find(|class| class.name == name))
        .map(|class| {
            if class.is_state {
                format!("{}::{}", class.state_of, class.name)
            } else {
                class.name.clone()
            }
        })
        .unwrap_or_else(|| function.owner.clone());
    let kind = match function.kind {
        FunctionKind::Method => "Method",
        FunctionKind::Global => "Global",
        FunctionKind::ReplaceGlobal => "ReplaceGlobal",
        FunctionKind::Replace => "Replace",
        FunctionKind::AddMethod => "AddMethod",
        FunctionKind::Wrap => "Wrap",
    };
    let parameters = function
        .params
        .iter()
        .map(|parameter| parameter.type_name.as_str())
        .collect::<Vec<_>>()
        .join(",");
    format!("{owner}:{kind}:{}({parameters})", function.name)
}

/// Serialize the signature, flags, returns, parameters and locals in the same
/// field order as the anonymous C# contract object.
pub fn function_contract(blob: &ScriptBlob, function: &ScriptFunction) -> String {
    fn property(value: &ScriptProperty) -> String {
        format!(
            "{{\"Name\":{},\"Type\":{},\"Flags\":{},\"Hint\":{},\"Binding\":{}}}",
            json_string(&value.name),
            json_string(&value.type_name),
            value.flags,
            json_string(&value.hint),
            json_string(&value.binding)
        )
    }
    fn properties(values: &[ScriptProperty]) -> String {
        format!(
            "[{}]",
            values.iter().map(property).collect::<Vec<_>>().join(",")
        )
    }
    format!(
        "{{\"Identity\":{},\"Flags\":{},\"Return\":{},\"Parameters\":{},\"Locals\":{}}}",
        json_string(&function_identity(blob, function)),
        function.flags,
        properties(&function.returns),
        properties(&function.params),
        properties(&function.locals)
    )
}

/// Decode instructions, remove line/target markers and resolve table entries
/// and relative jumps into stable symbolic operands.
pub fn instructions(
    blob: &ScriptBlob,
    function: &ScriptFunction,
) -> Result<Vec<String>, RecoveryCompareError> {
    let decoded = decode(&function.code)?;
    let filtered: Vec<_> = decoded
        .into_iter()
        .filter(|instruction| !matches!(instruction.op, Op::Line | Op::Target))
        .collect();
    let target = |offset: i32| -> String {
        filtered
            .iter()
            .position(|instruction| instruction.rt >= offset)
            .unwrap_or(filtered.len())
            .to_string()
    };
    let type_name = |index: i32| -> String {
        if index >= 0 && (index as usize) < blob.types.len() {
            let (name, kind) = &blob.types[index as usize];
            format!("{name}#{kind}")
        } else {
            format!("invalid:{index}")
        }
    };
    let function_name = |index: i32| -> Result<String, RecoveryCompareError> {
        if index <= 0 {
            return Ok(index.to_string());
        }
        let (name, owner) = blob.function_refs.get(index as usize - 1).ok_or_else(|| {
            RecoveryCompareError(format!("Invalid function reference index {index}."))
        })?;
        Ok(format!("{}.{}", type_name(*owner), name))
    };

    let mut result = Vec::with_capacity(filtered.len());
    for instruction in &filtered {
        let format = operand_format(instruction.op);
        let arg_count = format
            .chars()
            .filter(|kind| !matches!(kind, 'F' | 's'))
            .count();
        if arg_count != instruction.args.len() {
            return Err(RecoveryCompareError(format!(
                "Operand metadata mismatch for {:?}.",
                instruction.op
            )));
        }
        let mut operands = Vec::new();
        for (index, value) in instruction.args.iter().copied().enumerate() {
            if matches!(
                instruction.op,
                Op::FinalFunc | Op::VirtualFunc | Op::VirtualParentFunc
            ) && index < 2
            {
                continue;
            }
            if instruction.op == Op::EntryFunc && index == 0 {
                continue;
            }
            let kind = format.as_bytes()[index] as char;
            let operand = match kind {
                'n' => blob.names.get(value as usize).cloned().ok_or_else(|| {
                    RecoveryCompareError(format!("Invalid name reference {value}."))
                })?,
                't' => type_name(value),
                'f' => function_name(value)?,
                'h' if instruction.op == Op::Switch => target(instruction.rt_end + value),
                'h' if instruction.op == Op::SwitchLabel => target(
                    (if index == 0 {
                        instruction.rt + 3
                    } else {
                        instruction.rt_end
                    }) + value,
                ),
                'h' if matches!(
                    instruction.op,
                    Op::Jump | Op::JumpIfFalse | Op::Context | Op::Skip
                ) =>
                {
                    target(instruction.rt + 3 + value)
                }
                _ => value.to_string(),
            };
            operands.push(operand);
        }
        if let Some(text) = &instruction.text {
            operands.push(json_string(text));
        }
        if instruction.op == Op::FloatConst {
            operands.push(format!("{:08X}", instruction.float.to_bits()));
        }
        result.push(format!("{:?}:{}", instruction.op, operands.join("|")));
    }
    Ok(result)
}

fn json_string(value: &str) -> String {
    let mut result = String::with_capacity(value.len() + 2);
    result.push('"');
    for character in value.chars() {
        match character {
            '"' => result.push_str("\\\""),
            '\\' => result.push_str("\\\\"),
            '\u{0008}' => result.push_str("\\b"),
            '\u{000C}' => result.push_str("\\f"),
            '\n' => result.push_str("\\n"),
            '\r' => result.push_str("\\r"),
            '\t' => result.push_str("\\t"),
            '<' => result.push_str("\\u003C"),
            '>' => result.push_str("\\u003E"),
            '&' => result.push_str("\\u0026"),
            '\'' => result.push_str("\\u0027"),
            value if (value as u32) <= 0x1F || (value as u32) >= 0x7F => {
                let scalar = value as u32;
                if scalar <= 0xFFFF {
                    result.push_str(&format!("\\u{scalar:04X}"));
                } else {
                    let value = scalar - 0x1_0000;
                    let high = 0xD800 + (value >> 10);
                    let low = 0xDC00 + (value & 0x3FF);
                    result.push_str(&format!("\\u{high:04X}\\u{low:04X}"));
                }
            }
            value => result.push(value),
        }
    }
    result.push('"');
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script_blob::ScriptBlob;

    fn function(code: Vec<u8>) -> ScriptFunction {
        ScriptFunction {
            name: "Run".into(),
            owner: "C".into(),
            flags: 0,
            returns: vec![],
            params: vec![],
            locals: vec![],
            runtime_size: 0,
            code,
            kind: FunctionKind::Method,
            class: Some("C".into()),
        }
    }

    #[test]
    fn contract_has_stable_property_order_and_json_escaping() {
        let blob = ScriptBlob::default();
        let mut value = function(vec![]);
        value.params.push(ScriptProperty {
            name: "p\"x".into(),
            flags: 2,
            type_name: "Int32".into(),
            owner: String::new(),
            hint: String::new(),
            binding: String::new(),
        });
        let contract = function_contract(&blob, &value);
        assert!(contract.starts_with("{\"Identity\":\"C:Method:Run(Int32)\",\"Flags\":0"));
        assert!(contract.contains("p\\\"x"));
    }

    #[test]
    fn strips_line_markers_and_preserves_float_bits() {
        let blob = ScriptBlob::default();
        // FloatConst followed by a little-endian 1.0f operand.
        let body = function(vec![Op::FloatConst as u8, 0, 0, 128, 63]);
        let normalized = instructions(&blob, &body).unwrap();
        assert_eq!(normalized, vec!["FloatConst:3F800000"]);
    }
}
