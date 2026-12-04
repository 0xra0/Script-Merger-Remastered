//! Native RTTI metadata loader ported from `Standalone/Rtti.cs`.
//!
//! The embedded slim metadata is included verbatim from the C# assembly
//! resource. Record order and line-oriented parsing are retained.

use std::error::Error;
use std::fmt;
use std::io::{self, Write};
use std::path::Path;

const BUILTIN_RTTI: &str = include_str!("../data/rtti.txt");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RttiClass {
    pub name: String,
    pub base: Option<String>,
    pub properties: Vec<(String, String)>,
    pub methods: Vec<String>,
}

impl RttiClass {
    const ROOT_CLASSES: [&'static str; 2] = ["IScriptable", "ISerializable"];

    pub fn new(name: impl Into<String>, base: Option<String>) -> Self {
        Self {
            name: name.into(),
            base,
            properties: Vec::new(),
            methods: Vec::new(),
        }
    }

    pub fn is_struct(&self) -> bool {
        self.base.is_none() && !Self::ROOT_CLASSES.contains(&self.name.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RttiEnum {
    pub name: String,
    pub options: Vec<(String, i32)>,
}

impl RttiEnum {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            options: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Rtti {
    pub classes: Vec<RttiClass>,
    pub enums: Vec<RttiEnum>,
    pub global_functions: Vec<String>,
    pub simple_types: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RttiError(pub String);

impl fmt::Display for RttiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for RttiError {}

impl From<io::Error> for RttiError {
    fn from(value: io::Error) -> Self {
        Self(value.to_string())
    }
}

impl Rtti {
    /// Parse the embedded native declarations. The source is exactly the slim
    /// resource shipped by the original C# project.
    pub fn load_built_in() -> Result<Self, RttiError> {
        Self::load_slim(BUILTIN_RTTI)
    }

    /// Slim records: C class/base, P property/type, F method, G global,
    /// T simple type, E enum, O enum member/value.
    pub fn load_slim(text: &str) -> Result<Self, RttiError> {
        let mut rtti = Self::default();
        let mut class_index: Option<usize> = None;
        let mut enum_index: Option<usize> = None;

        for (line_number, line) in text.lines().enumerate() {
            if line.len() < 3 {
                continue;
            }
            let payload = line.get(2..).ok_or_else(|| {
                RttiError(format!(
                    "invalid slim RTTI record at line {}",
                    line_number + 1
                ))
            })?;
            let fields: Vec<&str> = payload.split('\t').collect();
            let first = || {
                fields.first().copied().ok_or_else(|| {
                    RttiError(format!(
                        "missing field in slim RTTI record at line {}",
                        line_number + 1
                    ))
                })
            };
            match line.as_bytes()[0] as char {
                'C' => {
                    let name = first()?.to_owned();
                    let base = fields
                        .get(1)
                        .filter(|value| !value.is_empty())
                        .map(|value| (*value).to_owned());
                    rtti.classes.push(RttiClass::new(name, base));
                    class_index = Some(rtti.classes.len() - 1);
                }
                'P' => {
                    if let Some(index) = class_index {
                        let name = first()?.to_owned();
                        let ty = fields
                            .get(1)
                            .ok_or_else(|| {
                                RttiError(format!(
                                    "missing property type in slim RTTI record at line {}",
                                    line_number + 1
                                ))
                            })?
                            .to_string();
                        rtti.classes[index].properties.push((name, ty));
                    }
                }
                'F' => {
                    if let Some(index) = class_index {
                        rtti.classes[index].methods.push(first()?.to_owned());
                    }
                }
                'G' => rtti.global_functions.push(first()?.to_owned()),
                'T' => rtti.simple_types.push(first()?.to_owned()),
                'E' => {
                    rtti.enums.push(RttiEnum::new(first()?.to_owned()));
                    enum_index = Some(rtti.enums.len() - 1);
                }
                'O' => {
                    if let Some(index) = enum_index {
                        let name = first()?.to_owned();
                        let raw_value = fields.get(1).ok_or_else(|| {
                            RttiError(format!(
                                "missing enum value in slim RTTI record at line {}",
                                line_number + 1
                            ))
                        })?;
                        let value = raw_value.parse::<i32>().map_err(|error| {
                            RttiError(format!(
                                "invalid enum value '{raw_value}' at line {}: {error}",
                                line_number + 1
                            ))
                        })?;
                        rtti.enums[index].options.push((name, value));
                    }
                }
                _ => {}
            }
        }
        Ok(rtti)
    }

    /// Parse the line-oriented XML RTTI dump format used by dumprtti.
    /// Attribute handling mirrors the C# implementation (including its
    /// intentionally small entity-decoding set).
    pub fn load_dump(text: &str) -> Self {
        let mut rtti = Self::default();
        let mut function_depth: i32 = 0;
        let mut skip_options = false;

        for raw in text.lines() {
            let line = raw.trim();
            if line.starts_with("<function") || line.starts_with("<globalFunction") {
                if function_depth == 0 {
                    if let Some(function_name) = attribute(line, "Name") {
                        if line.starts_with("<globalFunction") {
                            rtti.global_functions.push(function_name);
                        } else if let Some(class) = rtti.classes.last_mut() {
                            class.methods.push(function_name);
                        }
                    }
                }
                if !line.ends_with("/>") {
                    function_depth += 1;
                }
                continue;
            }
            if line.starts_with("</function") || line.starts_with("</globalFunction") {
                function_depth -= 1;
                continue;
            }
            if function_depth > 0 {
                continue;
            }

            if line.starts_with("<simple ") {
                if let Some(simple) = attribute(line, "Name") {
                    rtti.simple_types.push(simple);
                }
            } else if line.starts_with("<class ") {
                rtti.classes.push(RttiClass::new(
                    attribute(line, "Name").unwrap_or_default(),
                    attribute(line, "BaseClass"),
                ));
            } else if line.starts_with("<property ") {
                if let Some(class) = rtti.classes.last_mut() {
                    class.properties.push((
                        attribute(line, "Name").unwrap_or_default(),
                        attribute(line, "Type").unwrap_or_default(),
                    ));
                }
            } else if line.starts_with("<enum ") {
                skip_options = attribute(line, "IsScript").as_deref() == Some("true");
                if !skip_options {
                    rtti.enums
                        .push(RttiEnum::new(attribute(line, "Name").unwrap_or_default()));
                }
            } else if line.starts_with("<option ") && !skip_options {
                if let (Some(enumeration), Some(value)) = (
                    rtti.enums.last_mut(),
                    attribute(line, "Value").and_then(|value| value.parse::<i32>().ok()),
                ) {
                    enumeration
                        .options
                        .push((attribute(line, "Name").unwrap_or_default(), value));
                }
            }
        }
        rtti
    }

    /// Load either an XML dump or a slim text file by extension.
    /// Gzip input is deliberately reported as unsupported until the native
    /// gzip stream implementation is added; plain slim and XML are supported.
    pub fn load_path(path: impl AsRef<Path>) -> Result<Self, RttiError> {
        let path = path.as_ref();
        if path.to_string_lossy().to_ascii_lowercase().ends_with(".gz") {
            return Err(RttiError(
                "gzip-compressed RTTI input is not yet supported".to_owned(),
            ));
        }
        let text = std::fs::read_to_string(path)?;
        if path
            .extension()
            .is_some_and(|extension| extension.to_string_lossy().eq_ignore_ascii_case("xml"))
        {
            Ok(Self::load_dump(&text))
        } else {
            Self::load_slim(&text)
        }
    }

    /// Write the exact slim record layout, using LF line endings as in C#.
    pub fn write_slim<W: Write>(&self, writer: &mut W) -> io::Result<()> {
        for function in &self.global_functions {
            writeln!(writer, "G\t{function}")?;
        }
        for simple in &self.simple_types {
            writeln!(writer, "T\t{simple}")?;
        }
        for class in &self.classes {
            writeln!(
                writer,
                "C\t{}\t{}",
                class.name,
                class.base.as_deref().unwrap_or("")
            )?;
            for (name, ty) in &class.properties {
                writeln!(writer, "P\t{name}\t{ty}")?;
            }
            for method in &class.methods {
                writeln!(writer, "F\t{method}")?;
            }
        }
        for enumeration in &self.enums {
            writeln!(writer, "E\t{}", enumeration.name)?;
            for (name, value) in &enumeration.options {
                writeln!(writer, "O\t{name}\t{value}")?;
            }
        }
        Ok(())
    }
}

fn attribute(line: &str, key: &str) -> Option<String> {
    let marker = format!(" {key}=\"");
    let start = line.find(&marker)? + marker.len();
    let end = line[start..].find('"')? + start;
    Some(
        line[start..end]
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&amp;", "&"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slim_round_trip_preserves_record_order_and_values() {
        let input = "G\\tGlobalA\nT\\tSimpleA\nC\\tCObject\\t\nP\\tname\\tString\nF\\tRun\nE\\tMode\nO\\tFirst\\t0\n".replace("\\t", "\t");
        let parsed = Rtti::load_slim(&input).unwrap();
        let mut output = Vec::new();
        parsed.write_slim(&mut output).unwrap();
        assert_eq!(output, input.as_bytes());
    }

    #[test]
    fn embedded_rtti_resource_loads_and_has_native_records() {
        let rtti = Rtti::load_built_in().unwrap();
        assert!(!rtti.classes.is_empty());
        assert!(!rtti.global_functions.is_empty());
        assert!(rtti.classes.iter().any(|class| class.name == "CActor"));
    }

    #[test]
    fn embedded_rtti_writer_uses_csharp_canonical_group_order() {
        let rtti = Rtti::load_built_in().unwrap();
        let mut output = Vec::new();
        rtti.write_slim(&mut output).unwrap();
        let output = String::from_utf8(output).unwrap();
        let first_class = output.find("\nC\t").unwrap();
        let first_enum = output.find("\nE\t").unwrap();
        assert!(first_class < first_enum);
        assert!(!output[first_class..].contains("\nG\t"));
        assert!(!output[first_class..].contains("\nT\t"));
    }

    #[test]
    fn dump_parser_tracks_nested_functions_and_script_enums() {
        let dump = r#"
<class Name="CActor" BaseClass="CObject">
  <function Name="Move">
    <parameter Name="x" />
  </function>
  <enum Name="NativeMode" IsScript="false">
    <option Name="A" Value="2" />
  </enum>
  <enum Name="ScriptMode" IsScript="true">
    <option Name="Ignored" Value="0" />
  </enum>
</class>
<globalFunction Name="Global" />
"#;
        let rtti = Rtti::load_dump(dump);
        assert_eq!(rtti.classes[0].methods, vec!["Move"]);
        assert_eq!(rtti.enums.len(), 1);
        assert_eq!(rtti.enums[0].options, vec![("A".to_owned(), 2)]);
        assert_eq!(rtti.global_functions, vec!["Global"]);
    }
}
