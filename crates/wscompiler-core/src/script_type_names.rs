//! Converts blob reference type names to WitcherScript source syntax.

use std::error::Error;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeNameError(pub String);

impl fmt::Display for TypeNameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for TypeNameError {}

pub fn format_type(type_name: &str) -> Result<String, TypeNameError> {
    if type_name.starts_with("map:") {
        let parts: Vec<&str> = type_name.split(',').collect();
        let mut position = 0;
        return read_parts(&parts, &mut position);
    }
    if type_name.starts_with("array:") {
        let first_comma = type_name.find(',');
        let second_comma =
            first_comma.and_then(|first| type_name[first + 1..].find(',').map(|n| first + 1 + n));
        let element = match second_comma {
            Some(index) => &type_name[index + 1..],
            None => type_name.strip_prefix("array:").unwrap_or_default(),
        };
        return Ok(format!("array<{}>", format_type(element)?));
    }
    for prefix in ["handle:", "ptr:", "soft:"] {
        if let Some(rest) = type_name.strip_prefix(prefix) {
            return format_type(rest);
        }
    }
    Ok(match type_name {
        "Int32" => "int".to_owned(),
        "Float" => "float".to_owned(),
        "Bool" => "bool".to_owned(),
        "String" => "string".to_owned(),
        "CName" => "name".to_owned(),
        "Uint8" => "byte".to_owned(),
        other => other.to_owned(),
    })
}

fn read_parts(parts: &[&str], position: &mut usize) -> Result<String, TypeNameError> {
    let value = parts
        .get(*position)
        .copied()
        .ok_or_else(|| TypeNameError("Invalid container type metadata.".to_owned()))?;
    *position += 1;

    if value == "map:2" || value == "array:2" {
        if parts.get(*position).copied() != Some("0") {
            return Err(TypeNameError("Invalid container type metadata.".to_owned()));
        }
        *position += 1;
        let first = read_parts(parts, position)?;
        if value == "array:2" {
            Ok(format!("array<{first}>"))
        } else {
            let second = read_parts(parts, position)?;
            Ok(format!("map<{first}, {second}>"))
        }
    } else {
        format_type(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_primitive_and_wrapped_types() {
        assert_eq!(format_type("Int32").unwrap(), "int");
        assert_eq!(format_type("handle:ptr:Float").unwrap(), "float");
    }

    #[test]
    fn formats_nested_array_and_map_types() {
        assert_eq!(format_type("array:2,0,Int32").unwrap(), "array<int>");
        assert_eq!(
            format_type("map:2,0,Int32,String").unwrap(),
            "map<int, string>"
        );
        assert_eq!(
            format_type("map:2,0,array:2,0,Int32,String").unwrap(),
            "map<array<int>, string>"
        );
    }
}
