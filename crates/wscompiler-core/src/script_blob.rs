//! Reader for the Witcher 3 Remastered `.rsblob` container.
//!
//! The layout and validation order follow `WSCompiler.Core/ScriptBlob.cs`.
//! All fixed-width integers and floats are explicitly little-endian, matching
//! the original Windows/x64 implementation.

use crate::bytecode::{read_vlq, BytecodeError};
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::fmt;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobError(pub String);

impl fmt::Display for BlobError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for BlobError {}

impl From<BytecodeError> for BlobError {
    fn from(value: BytecodeError) -> Self {
        Self(value.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptProperty {
    pub name: String,
    pub flags: i32,
    pub type_name: String,
    pub owner: String,
    pub hint: String,
    pub binding: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FunctionKind {
    Method,
    Global,
    ReplaceGlobal,
    Replace,
    AddMethod,
    Wrap,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptFunction {
    pub name: String,
    pub owner: String,
    pub flags: i32,
    pub returns: Vec<ScriptProperty>,
    pub params: Vec<ScriptProperty>,
    pub locals: Vec<ScriptProperty>,
    pub runtime_size: i32,
    pub code: Vec<u8>,
    pub kind: FunctionKind,
    /// The owning class name for class methods; `None` for free-standing functions.
    pub class: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ScriptDefault {
    pub property: String,
    pub value: String,
    pub children: Vec<ScriptDefaultNode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ScriptDefaultNode {
    pub key: String,
    pub value: String,
    pub children: Vec<ScriptDefaultNode>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptEnum {
    pub name: String,
    pub members: Vec<(String, i32)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptStruct {
    pub name: String,
    pub flags: i32,
    pub properties: Vec<ScriptProperty>,
    pub defaults: Vec<ScriptDefault>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptClass {
    pub name: String,
    pub base: String,
    pub state_of: String,
    pub is_state: bool,
    pub flags: i32,
    pub properties: Vec<ScriptProperty>,
    pub functions: Vec<ScriptFunction>,
    pub defaults: Vec<ScriptDefault>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ScriptBlob {
    pub file_path: String,
    pub version: i32,
    pub platform: String,
    pub build: String,
    pub configuration: String,
    pub enums: Vec<ScriptEnum>,
    pub structs: Vec<ScriptStruct>,
    pub classes: Vec<ScriptClass>,
    pub globals: Vec<ScriptFunction>,
    pub replaced_globals: Vec<ScriptFunction>,
    pub replaced: Vec<ScriptFunction>,
    pub added_methods: Vec<ScriptFunction>,
    pub wrapped: Vec<ScriptFunction>,
    pub added_fields: Vec<ScriptProperty>,
    pub types: Vec<(String, i32)>,
    pub imported_properties: Vec<(String, i32, i32)>,
    pub function_refs: Vec<(String, i32)>,
    pub names: Vec<String>,
}

impl ScriptBlob {
    pub fn looks_like_blob(path: impl AsRef<Path>) -> bool {
        path.as_ref()
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("rsblob"))
    }

    pub fn open(path: impl AsRef<Path>) -> Result<Self, BlobError> {
        let path = path.as_ref();
        let data = fs::read(path).map_err(|error| BlobError(error.to_string()))?;
        Self::from_bytes(&data, path.to_string_lossy().into_owned())
    }

    pub fn from_bytes(data: &[u8], identity: impl Into<String>) -> Result<Self, BlobError> {
        let mut blob = Self {
            file_path: identity.into(),
            ..Self::default()
        };
        blob.read(data)?;
        Ok(blob)
    }

    pub fn all_functions(&self) -> Vec<&ScriptFunction> {
        let mut result = Vec::new();
        for class in &self.classes {
            result.extend(class.functions.iter());
        }
        result.extend(self.globals.iter());
        result.extend(self.replaced_globals.iter());
        result.extend(self.replaced.iter());
        result.extend(self.added_methods.iter());
        result.extend(self.wrapped.iter());
        result
    }

    fn read(&mut self, data: &[u8]) -> Result<(), BlobError> {
        if data.len() < 16 {
            return Err(BlobError(
                "The file is too small to be a script blob.".to_owned(),
            ));
        }

        let table_at = i32::from_le_bytes(data[data.len() - 4..].try_into().unwrap());
        if table_at <= 0 || table_at as usize >= data.len() - 4 {
            return Err(BlobError(
                "Not a compiled script blob (no name table).".to_owned(),
            ));
        }
        let table_at = table_at as usize;

        // Read the name table first because all other sections refer to it.
        let mut name_reader = BlobReader::new(data, table_at, &[]);
        let count = name_reader.u32()?;
        if count < 0 || count as usize > data.len() - table_at - 4 {
            return Err(BlobError(
                "Invalid script blob name-table count.".to_owned(),
            ));
        }
        let mut names = Vec::with_capacity(count as usize);
        for _ in 0..count {
            names.push(name_reader.string()?);
        }
        self.names = names;

        let mut reader = BlobReader::new(data, 0, &self.names);
        self.version = reader.u32()?;
        if self.version != 1 {
            return Err(BlobError(format!(
                "Unsupported script blob version {}.",
                self.version
            )));
        }
        self.platform = reader.string()?;
        self.build = reader.string()?;
        reader.skip(8)?;
        self.configuration = reader.string()?;

        for _ in 0..reader.count()? {
            let name = reader.name()?.to_owned();
            let mut members = Vec::new();
            for _ in 0..reader.count()? {
                members.push((reader.name()?.to_owned(), reader.vlq()?));
            }
            self.enums.push(ScriptEnum { name, members });
        }

        for _ in 0..reader.count()? {
            let name = reader.name()?.to_owned();
            let flags = reader.vlq()?;
            let properties = read_properties(&mut reader)?;
            let defaults = read_defaults(&mut reader, 0)?;
            self.structs.push(ScriptStruct {
                name,
                flags,
                properties,
                defaults,
            });
        }

        for _ in 0..reader.count()? {
            let name = reader.name()?.to_owned();
            let base = reader.name()?.to_owned();
            let state_of = reader.name()?.to_owned();
            let is_state = reader.u8()? != 0;
            let flags = reader.vlq()?;
            let properties = read_properties(&mut reader)?;
            let mut class = ScriptClass {
                name: name.clone(),
                base,
                state_of,
                is_state,
                flags,
                properties,
                functions: Vec::new(),
                defaults: Vec::new(),
            };
            for _ in 0..reader.count()? {
                class.functions.push(read_function(
                    &mut reader,
                    FunctionKind::Method,
                    Some(name.clone()),
                )?);
            }
            class.defaults = read_defaults(&mut reader, 0)?;
            self.classes.push(class);
        }

        read_functions(&mut reader, &mut self.globals, FunctionKind::Global)?;
        read_functions(
            &mut reader,
            &mut self.replaced_globals,
            FunctionKind::ReplaceGlobal,
        )?;
        read_functions(&mut reader, &mut self.replaced, FunctionKind::Replace)?;
        read_functions(
            &mut reader,
            &mut self.added_methods,
            FunctionKind::AddMethod,
        )?;
        read_functions(&mut reader, &mut self.wrapped, FunctionKind::Wrap)?;
        self.added_fields = read_properties(&mut reader)?;

        for _ in 0..reader.count()? {
            self.types.push((reader.name()?.to_owned(), reader.vlq()?));
        }
        for _ in 0..reader.count()? {
            self.imported_properties.push((
                reader.name()?.to_owned(),
                reader.vlq()?,
                reader.vlq()?,
            ));
        }
        for _ in 0..reader.count()? {
            self.function_refs
                .push((reader.name()?.to_owned(), reader.vlq()?));
        }

        if reader.position != table_at {
            return Err(BlobError(
                "The script blob did not read through to its name table.".to_owned(),
            ));
        }
        Ok(())
    }
}

fn read_functions(
    reader: &mut BlobReader<'_, '_>,
    target: &mut Vec<ScriptFunction>,
    kind: FunctionKind,
) -> Result<(), BlobError> {
    for _ in 0..reader.count()? {
        target.push(read_function(reader, kind, None)?);
    }
    Ok(())
}

fn read_function(
    reader: &mut BlobReader<'_, '_>,
    kind: FunctionKind,
    class: Option<String>,
) -> Result<ScriptFunction, BlobError> {
    let name = reader.name()?.to_owned();
    let owner = reader.name()?.to_owned();
    let flags = reader.vlq()?;
    let returns = read_properties(reader)?;
    let params = read_properties(reader)?;
    let locals = read_properties(reader)?;
    let code_length = reader
        .vlq()?
        .checked_sub(4)
        .ok_or_else(|| BlobError("Invalid bytecode size.".to_owned()))?;
    let runtime_size = reader.u32()?;
    let code = reader.bytes(code_length)?;

    Ok(ScriptFunction {
        name,
        owner,
        flags,
        returns,
        params,
        locals,
        runtime_size,
        code,
        kind,
        class,
    })
}

fn read_properties(reader: &mut BlobReader<'_, '_>) -> Result<Vec<ScriptProperty>, BlobError> {
    let mut properties = Vec::new();
    for _ in 0..reader.count()? {
        let name = reader.name()?.to_owned();
        let hint = reader.string()?;
        let flags = reader.vlq()?;
        let type_name = reader.name()?.to_owned();
        let owner = reader.name()?.to_owned();
        let binding = reader.name()?.to_owned();
        properties.push(ScriptProperty {
            name,
            flags,
            type_name,
            owner,
            hint,
            binding,
        });
    }
    Ok(properties)
}

fn read_defaults(
    reader: &mut BlobReader<'_, '_>,
    depth: usize,
) -> Result<Vec<ScriptDefault>, BlobError> {
    let mut defaults = Vec::new();
    for _ in 0..reader.count()? {
        let property = reader.name()?.to_owned();
        let node = read_default_node(reader, depth)?;
        defaults.push(ScriptDefault {
            property,
            value: node.value,
            children: node.children,
        });
    }
    Ok(defaults)
}

fn read_default_node(
    reader: &mut BlobReader<'_, '_>,
    depth: usize,
) -> Result<ScriptDefaultNode, BlobError> {
    if depth > 128 {
        return Err(BlobError(
            "Default values are nested too deeply.".to_owned(),
        ));
    }
    let key = reader.name()?.to_owned();
    let value = reader.string()?;
    let mut children = Vec::new();
    for _ in 0..reader.count()? {
        children.push(read_default_node(reader, depth + 1)?);
    }
    Ok(ScriptDefaultNode {
        key,
        value,
        children,
    })
}

struct BlobReader<'data, 'names> {
    data: &'data [u8],
    position: usize,
    names: &'names [String],
}

impl<'data, 'names> BlobReader<'data, 'names> {
    fn new(data: &'data [u8], position: usize, names: &'names [String]) -> Self {
        Self {
            data,
            position,
            names,
        }
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.position)
    }

    fn take(&mut self, length: usize) -> Result<&'data [u8], BlobError> {
        let end = self
            .position
            .checked_add(length)
            .filter(|end| *end <= self.data.len())
            .ok_or_else(|| BlobError("Truncated script blob.".to_owned()))?;
        let result = &self.data[self.position..end];
        self.position = end;
        Ok(result)
    }

    fn u8(&mut self) -> Result<u8, BlobError> {
        Ok(self.take(1)?[0])
    }

    fn u32(&mut self) -> Result<i32, BlobError> {
        let bytes = self.take(4)?;
        Ok(i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }

    fn skip(&mut self, length: usize) -> Result<(), BlobError> {
        self.take(length).map(|_| ())
    }

    fn bytes(&mut self, length: i32) -> Result<Vec<u8>, BlobError> {
        if length < 0 || length as usize > self.remaining() {
            return Err(BlobError("Invalid bytecode size.".to_owned()));
        }
        Ok(self.take(length as usize)?.to_vec())
    }

    fn vlq(&mut self) -> Result<i32, BlobError> {
        Ok(read_vlq(self.data, &mut self.position)?)
    }

    fn count(&mut self) -> Result<usize, BlobError> {
        let value = self.vlq()?;
        if value < 0 || value as usize > self.remaining() {
            return Err(BlobError("Invalid table count.".to_owned()));
        }
        Ok(value as usize)
    }

    fn string(&mut self) -> Result<String, BlobError> {
        let raw_length = self.vlq()?;
        let length = raw_length
            .checked_abs()
            .ok_or_else(|| BlobError("Invalid string length.".to_owned()))?
            as usize;
        let bytes = self.take(length)?;
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }

    fn name(&mut self) -> Result<&'names str, BlobError> {
        let index = self.vlq()?;
        if index < 0 || index as usize >= self.names.len() {
            return Err(BlobError("Invalid name table reference.".to_owned()));
        }
        Ok(&self.names[index as usize])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_blob() -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&1_i32.to_le_bytes()); // version
        bytes.push(0); // platform
        bytes.push(0); // build
        bytes.extend_from_slice(&[0; 8]); // reserved header bytes
        bytes.push(0); // configuration
        bytes.extend_from_slice(&[0; 12]); // all twelve table counts
        let table_at = bytes.len() as i32;
        bytes.extend_from_slice(&0_i32.to_le_bytes()); // name table count
        bytes.extend_from_slice(&table_at.to_le_bytes()); // final name-table pointer
        bytes
    }

    #[test]
    fn reads_empty_valid_blob_and_preserves_metadata() {
        let blob = ScriptBlob::from_bytes(&empty_blob(), "fixture.rsblob").unwrap();
        assert_eq!(blob.version, 1);
        assert_eq!(blob.file_path, "fixture.rsblob");
        assert!(blob.enums.is_empty());
        assert!(blob.classes.is_empty());
        assert!(blob.all_functions().is_empty());
    }

    #[test]
    fn rejects_invalid_name_table_pointer() {
        let mut bytes = empty_blob();
        let end = bytes.len();
        bytes[end - 4..].copy_from_slice(&0_i32.to_le_bytes());
        let error = ScriptBlob::from_bytes(&bytes, "broken.rsblob").unwrap_err();
        assert_eq!(
            error.to_string(),
            "Not a compiled script blob (no name table)."
        );
    }

    #[test]
    fn detects_extension_case_insensitively() {
        assert!(ScriptBlob::looks_like_blob("mods\nMyMod.RSBLOB"));
        assert!(!ScriptBlob::looks_like_blob("mods\nMyMod.ws"));
    }
}
