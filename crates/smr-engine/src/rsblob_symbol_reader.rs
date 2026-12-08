//! Fast semantic-symbol reader for Witcher 3 Remastered `.rsblob` files.
//!
//! This is the Rust counterpart of
//! `WitcherScriptMerger.Engine/FileIndex/RsBlobSymbolReader.cs`. It reads only
//! declaration metadata, skips compiled function bodies, and produces the
//! symbol/dependency projection consumed by the blob conflict index.

use crate::blob_dependency_analysis::{
    BlobDependencyEnumDefinition, BlobDependencyEnumMember, BlobDependencyMetadata,
    BlobDependencyRequirement, BlobDependencyRequirementKind, BlobDependencyTypeParent,
};
use crate::scoped_script_member::{normalize_type, ScopedScriptMember};
use crate::script_symbol_cache::{
    RsBlobSymbolCache, RsBlobSymbolCacheResult, ScriptSemanticSymbol, ScriptSymbolCacheError,
    ScriptSymbolParseResult,
};
use crate::script_symbols::{script_symbol_key, ScriptSymbolKeyError, ScriptSymbolKind};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fmt;
use std::fs;
use std::io;
use std::path::Path;
use wscompiler_core::script_blob::ScriptDefaultNode;

const MAXIMUM_COLLECTION_COUNT: usize = 1_000_000;
const MAXIMUM_STRING_BYTES: usize = 16 * 1024 * 1024;
const MAXIMUM_DEFAULT_VALUE_DEPTH: usize = 64;
const MAXIMUM_FUNCTION_BYTECODE_BYTES: usize = MAXIMUM_STRING_BYTES * 16;
const FUNCTION_IMPORT: u32 = 0x1;
const FUNCTION_NATIVE: u32 = 0x200;

/// A symbol extracted from a compiled script blob.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct RsBlobSymbol {
    pub key: String,
    pub kind: ScriptSymbolKind,
    pub member: Option<ScopedScriptMember>,
}

/// Header metadata, semantic symbols and dependency facts extracted from one
/// `.rsblob` file. This has the same property shape as the C# record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct RsBlobSymbolIndex {
    pub format_version: u32,
    pub build_platform: String,
    pub build_version: String,
    pub build_configuration: String,
    pub symbols: Vec<RsBlobSymbol>,
    pub dependencies: BlobDependencyMetadata,
}

/// Errors raised when a compiled blob cannot be safely indexed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RsBlobSymbolReaderError {
    InvalidPath(String),
    Io(String),
    InvalidData(String),
}

impl fmt::Display for RsBlobSymbolReaderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath(message) | Self::Io(message) | Self::InvalidData(message) => {
                f.write_str(message)
            }
        }
    }
}

impl Error for RsBlobSymbolReaderError {}

impl From<io::Error> for RsBlobSymbolReaderError {
    fn from(value: io::Error) -> Self {
        Self::Io(value.to_string())
    }
}

impl From<ScriptSymbolKeyError> for RsBlobSymbolReaderError {
    fn from(value: ScriptSymbolKeyError) -> Self {
        Self::InvalidData(value.to_string())
    }
}

/// Reads declaration metadata without decompiling function bodies.
pub struct RsBlobSymbolReader;

impl RsBlobSymbolReader {
    pub fn read(path: impl AsRef<Path>) -> Result<RsBlobSymbolIndex, RsBlobSymbolReaderError> {
        let path = path.as_ref();
        if path.as_os_str().is_empty() || path.to_string_lossy().trim().is_empty() {
            return Err(RsBlobSymbolReaderError::InvalidPath(
                "An rsblob path is required.".to_owned(),
            ));
        }
        let data = fs::read(path)?;
        Self::read_bytes(&data)
    }

    pub fn read_bytes(data: &[u8]) -> Result<RsBlobSymbolIndex, RsBlobSymbolReaderError> {
        if data.len() < 20 {
            return Err(invalid_data(
                "The precompiled.rsblob file is too small to contain a valid header.",
            ));
        }

        let pointer_bytes: [u8; 4] = data[data.len() - 4..]
            .try_into()
            .map_err(|_| invalid_data("The precompiled.rsblob string-table offset is invalid."))?;
        let string_table_offset = u32::from_le_bytes(pointer_bytes);
        let string_table_offset = i32::try_from(string_table_offset).map_err(|_| {
            invalid_data("The precompiled.rsblob string-table offset is outside the file.")
        })?;
        let string_table_offset = string_table_offset as usize;
        if string_table_offset == 0 || string_table_offset >= data.len() - 4 {
            return Err(invalid_data(
                "The precompiled.rsblob string-table offset is outside the file.",
            ));
        }

        let strings = read_string_table(data, string_table_offset)?;
        let mut reader = BlobReader::new(data, 0, string_table_offset, &strings)?;
        let format_version = reader.read_u32()?;
        if format_version != 1 {
            return Err(invalid_data(format!(
                "Unsupported precompiled.rsblob format version {format_version}; expected version 1."
            )));
        }

        let build_platform = reader.read_string()?;
        let build_version = reader.read_string()?;
        reader.skip(8, "build timestamp")?;
        let build_configuration = reader.read_string()?;

        let mut sections = BlobSections::default();
        sections.read_definitions(&mut reader)?;
        sections.read_imports(&mut reader)?;
        sections.add_symbol_requirements();
        let symbols = sections.indexed_symbols()?;
        let dependencies = sections.dependencies();

        Ok(RsBlobSymbolIndex {
            format_version,
            build_platform,
            build_version,
            build_configuration,
            symbols,
            dependencies,
        })
    }

    /// Read through the schema-5 persistent cache. A cache hit returns the
    /// exact same semantic symbols/dependencies without reparsing the blob.
    pub fn read_cached(
        path: impl AsRef<Path>,
        cache: &RsBlobSymbolCache,
    ) -> Result<RsBlobSymbolCacheResult, ScriptSymbolCacheError> {
        let path = path.as_ref().to_path_buf();
        cache.get_or_create_index(&path, || {
            let index = Self::read(&path)
                .map_err(|error| ScriptSymbolCacheError::Parser(error.to_string()))?;
            Ok(ScriptSymbolParseResult {
                symbols: index
                    .symbols
                    .into_iter()
                    .map(|symbol| ScriptSemanticSymbol {
                        key: symbol.key,
                        kind: symbol.kind,
                        member: symbol.member,
                    })
                    .collect(),
                dependencies: index.dependencies,
            })
        })
    }
}

fn invalid_data(message: impl Into<String>) -> RsBlobSymbolReaderError {
    RsBlobSymbolReaderError::InvalidData(message.into())
}

fn read_string_table(
    data: &[u8],
    string_table_offset: usize,
) -> Result<Vec<String>, RsBlobSymbolReaderError> {
    let mut reader = BlobReader::new(data, string_table_offset, data.len() - 4, &[])?;
    let count = reader.read_u32_count("string table")?;
    let mut strings = Vec::with_capacity(count);
    for _ in 0..count {
        strings.push(reader.read_string()?);
    }
    Ok(strings)
}

#[derive(Debug, Default)]
struct BlobSections {
    // The key is the OrdinalIgnoreCase identity; the value retains the first
    // spelling inserted into the C# Dictionary and the combined flags.
    symbols: HashMap<String, (String, ScriptSymbolKind)>,
    types: Vec<String>,
    type_keys: HashSet<String>,
    requirements: Vec<BlobDependencyRequirement>,
    enums: Vec<BlobDependencyEnumDefinition>,
    members: Vec<ScopedScriptMember>,
    parents: Vec<BlobDependencyTypeParent>,
}

impl BlobSections {
    fn read_definitions(
        &mut self,
        reader: &mut BlobReader<'_, '_>,
    ) -> Result<(), RsBlobSymbolReaderError> {
        for _ in 0..reader.read_compressed_int32_count("enum definitions")? {
            self.enums.push(read_enum(reader, &mut self.symbols)?);
        }
        for _ in 0..reader.read_compressed_int32_count("struct definitions")? {
            read_struct(reader, &mut self.symbols)?;
        }
        for _ in 0..reader.read_compressed_int32_count("class definitions")? {
            self.read_class(reader)?;
        }
        read_function_array(
            reader,
            &mut self.symbols,
            Some("Global"),
            ScriptSymbolKind::GLOBAL_FUNCTION,
            "global functions",
        )?;
        read_function_array(
            reader,
            &mut self.symbols,
            Some("Global"),
            ScriptSymbolKind::GLOBAL_REPLACEMENT,
            "global replacement functions",
        )?;
        read_function_array(
            reader,
            &mut self.symbols,
            None,
            ScriptSymbolKind::CLASS_REPLACEMENT,
            "class replacement functions",
        )?;
        read_function_array(
            reader,
            &mut self.symbols,
            None,
            ScriptSymbolKind::ADDED_FUNCTION,
            "added functions",
        )?;
        read_function_array(
            reader,
            &mut self.symbols,
            None,
            ScriptSymbolKind::WRAPPED_FUNCTION,
            "wrapped functions",
        )?;
        for _ in 0..reader.read_compressed_int32_count("added properties")? {
            let property = read_property(reader)?;
            let owner = property.class_name.clone();
            require_type(&mut self.requirements, &owner);
            self.members.push(property.into_member(&owner, true)?);
        }
        Ok(())
    }

    fn read_class(
        &mut self,
        reader: &mut BlobReader<'_, '_>,
    ) -> Result<(), RsBlobSymbolReaderError> {
        let class_name = reader.read_name()?;
        let parent_name = reader.read_name()?;
        let state_machine_name = reader.read_name()?;
        let is_state = reader.read_byte()? != 0;
        let class_scope = if is_state && !state_machine_name.trim().is_empty() {
            format!("{state_machine_name}State{class_name}")
        } else {
            class_name.clone()
        };

        // States are owned by their state machine and are not global classes.
        if !is_state {
            self.add_type(&class_name);
            if !parent_name.trim().is_empty() {
                self.parents.push(BlobDependencyTypeParent {
                    name: class_name.clone(),
                    parent: parent_name.clone(),
                });
                self.requirements.push(BlobDependencyRequirement {
                    key: parent_name,
                    kind: BlobDependencyRequirementKind::BaseClass,
                });
            }
        }

        let _class_flags = reader.read_compressed_u32()?;
        for _ in 0..reader.read_compressed_int32_count("class properties")? {
            let property = read_property(reader)?;
            if property.flags & 0x4000 == 0 {
                self.members
                    .push(property.into_member(&class_scope, false)?);
            }
        }
        for _ in 0..reader.read_compressed_int32_count("class functions")? {
            let function = read_function(reader)?;
            let kind = if function.is_external {
                ScriptSymbolKind::EXTERNAL_FUNCTION
            } else {
                ScriptSymbolKind::CLASS_FUNCTION
            };
            add_function_symbol(&mut self.symbols, &class_scope, &function.name, kind)?;
        }
        for _ in 0..reader.read_compressed_int32_count("class default values")? {
            let property = reader.read_name()?;
            let value = read_default_value(reader, 0)?;
            self.add_default_members(&class_scope, &property, &value)?;
        }
        Ok(())
    }

    fn read_imports(
        &mut self,
        reader: &mut BlobReader<'_, '_>,
    ) -> Result<(), RsBlobSymbolReaderError> {
        for _ in 0..reader.read_compressed_int32_count("imported types")? {
            let name = reader.read_name()?;
            require_type(&mut self.requirements, &name);
            let _reference = reader.read_compressed_u32()?;
        }
        for _ in 0..reader.read_compressed_int32_count("imported properties")? {
            let _name = reader.read_name()?;
            let _class_reference = reader.read_compressed_u32()?;
            let _property_reference = reader.read_compressed_u32()?;
        }
        for _ in 0..reader.read_compressed_int32_count("imported functions")? {
            let _name = reader.read_name()?;
            let _reference = reader.read_compressed_u32()?;
        }
        Ok(())
    }

    fn add_symbol_requirements(&mut self) {
        let entries: Vec<(String, ScriptSymbolKind)> = self.symbols.values().cloned().collect();
        for (key, kind) in entries {
            if kind.contains_any(
                ScriptSymbolKind::ENUM_DEFINITION | ScriptSymbolKind::STRUCT_DEFINITION,
            ) {
                if let Some(name) = key.split('\\').next_back() {
                    self.add_type(name);
                }
            }
            if kind.contains_any(
                ScriptSymbolKind::WRAPPED_FUNCTION
                    | ScriptSymbolKind::CLASS_REPLACEMENT
                    | ScriptSymbolKind::GLOBAL_REPLACEMENT,
            ) {
                self.requirements.push(BlobDependencyRequirement {
                    key: key.clone(),
                    kind: BlobDependencyRequirementKind::Function,
                });
            }
            if kind.contains_any(ScriptSymbolKind::ADDED_FUNCTION) {
                let scope = key.split('\\').nth(1).unwrap_or_default();
                if !scope.eq_ignore_ascii_case("Global") {
                    require_type(&mut self.requirements, scope);
                }
            }
        }
    }

    fn add_type(&mut self, name: &str) {
        let key = name.to_uppercase();
        if self.type_keys.insert(key) {
            self.types.push(name.to_owned());
        }
    }

    fn add_default_members(
        &mut self,
        scope: &str,
        property: &str,
        node: &DefaultNode,
    ) -> Result<(), RsBlobSymbolReaderError> {
        if !node.children.is_empty() && node.children.iter().all(|child| !child.key.is_empty()) {
            for child in &node.children {
                self.add_default_members(scope, &format!("{property}.{}", child.key), child)?;
            }
        } else {
            let value = if node.children.is_empty() {
                node.value.clone()
            } else {
                serialize_dotnet_json(&node.to_script_default_node())?
            };
            self.members.push(ScopedScriptMember {
                owner: scope.to_owned(),
                name: property.to_owned(),
                type_name: String::new(),
                flags: 0,
                binding: String::new(),
                value,
                is_default: true,
                is_annotation: false,
            });
        }
        Ok(())
    }

    fn indexed_symbols(&mut self) -> Result<Vec<RsBlobSymbol>, RsBlobSymbolReaderError> {
        let mut members_by_key = HashMap::<String, ScopedScriptMember>::new();
        for member in &self.members {
            let key = member
                .key()
                .map_err(|error| invalid_data(error.to_string()))?;
            members_by_key.insert(key.to_uppercase(), member.clone());
        }

        // The C# dictionary indexer replaces a member symbol's kind instead of
        // OR-combining it, while preserving an existing key's original spelling.
        for member in &self.members {
            let key = member
                .key()
                .map_err(|error| invalid_data(error.to_string()))?;
            let folded = key.to_uppercase();
            let entry = self
                .symbols
                .entry(folded)
                .or_insert_with(|| (key, member.kind()));
            entry.1 = member.kind();
        }

        let mut entries: Vec<(String, ScriptSymbolKind)> = self.symbols.values().cloned().collect();
        entries.sort_by(|left, right| ordinal_ignore_case_cmp(&left.0, &right.0));
        Ok(entries
            .into_iter()
            .map(|(key, kind)| RsBlobSymbol {
                member: members_by_key.get(&key.to_uppercase()).cloned(),
                key,
                kind,
            })
            .collect())
    }

    fn dependencies(&self) -> BlobDependencyMetadata {
        let mut types = self.types.clone();
        types.sort_by(|left, right| ordinal_ignore_case_cmp(left, right));

        let mut requirements = Vec::new();
        let mut seen = HashSet::new();
        for item in &self.requirements {
            if seen.insert((item.key.clone(), item.kind)) {
                requirements.push(item.clone());
            }
        }
        requirements.sort_by(|left, right| {
            ordinal_ignore_case_cmp(&left.key, &right.key)
                .then_with(|| (left.kind as u8).cmp(&(right.kind as u8)))
        });

        BlobDependencyMetadata {
            types,
            requirements,
            enums: self.enums.clone(),
            type_parents: self.parents.clone(),
        }
    }
}

fn read_enum(
    reader: &mut BlobReader<'_, '_>,
    symbols: &mut HashMap<String, (String, ScriptSymbolKind)>,
) -> Result<BlobDependencyEnumDefinition, RsBlobSymbolReaderError> {
    let name = reader.read_name()?;
    add_symbol(
        symbols,
        ScriptSymbolKind::ENUM_DEFINITION,
        &["Enums", &name],
    )?;
    let count = reader.read_compressed_u32_count("enum members", MAXIMUM_COLLECTION_COUNT)?;
    let mut members = Vec::with_capacity(count);
    for _ in 0..count {
        members.push(BlobDependencyEnumMember {
            name: reader.read_name()?,
            value: reader.read_compressed_i32()?,
        });
    }
    Ok(BlobDependencyEnumDefinition { name, members })
}

fn read_struct(
    reader: &mut BlobReader<'_, '_>,
    symbols: &mut HashMap<String, (String, ScriptSymbolKind)>,
) -> Result<(), RsBlobSymbolReaderError> {
    let name = reader.read_name()?;
    add_symbol(
        symbols,
        ScriptSymbolKind::STRUCT_DEFINITION,
        &["Types", &name],
    )?;
    let _flags = reader.read_compressed_u32()?;
    for _ in 0..reader.read_compressed_int32_count("struct properties")? {
        let _property = read_property(reader)?;
    }
    for _ in 0..reader.read_compressed_int32_count("struct default values")? {
        let _property = reader.read_name()?;
        let _value = read_default_value(reader, 0)?;
    }
    Ok(())
}

fn read_function_array(
    reader: &mut BlobReader<'_, '_>,
    symbols: &mut HashMap<String, (String, ScriptSymbolKind)>,
    fixed_scope: Option<&str>,
    kind: ScriptSymbolKind,
    description: &str,
) -> Result<(), RsBlobSymbolReaderError> {
    for _ in 0..reader.read_compressed_int32_count(description)? {
        let function = read_function(reader)?;
        let scope = fixed_scope.unwrap_or(&function.override_class);
        let symbol_kind = if kind == ScriptSymbolKind::GLOBAL_FUNCTION && function.is_external {
            ScriptSymbolKind::EXTERNAL_FUNCTION
        } else {
            kind
        };
        add_function_symbol(symbols, scope, &function.name, symbol_kind)?;
    }
    Ok(())
}

#[derive(Debug)]
struct FunctionDefinition {
    name: String,
    override_class: String,
    is_external: bool,
}

fn read_function(
    reader: &mut BlobReader<'_, '_>,
) -> Result<FunctionDefinition, RsBlobSymbolReaderError> {
    let name = reader.read_name()?;
    let override_class = reader.read_name()?;
    let flags = reader.read_compressed_u32()?;
    if reader.read_byte()? != 0 {
        let _return_property = read_property(reader)?;
    }
    for _ in 0..reader.read_compressed_int32_count("function parameters")? {
        let _parameter = read_property(reader)?;
    }
    for _ in 0..reader.read_compressed_int32_count("function locals")? {
        let _local = read_property(reader)?;
    }
    let bytecode_length =
        reader.read_compressed_u32_count("function bytecode", MAXIMUM_FUNCTION_BYTECODE_BYTES)?;
    reader.skip(bytecode_length, "function bytecode")?;

    let is_external =
        flags & FUNCTION_IMPORT != 0 || (bytecode_length == 0 && flags & FUNCTION_NATIVE != 0);
    Ok(FunctionDefinition {
        name,
        override_class,
        is_external,
    })
}

#[derive(Debug)]
struct PropertyDefinition {
    name: String,
    class_name: String,
    type_name: String,
    flags: u32,
    binding: String,
}

impl PropertyDefinition {
    fn into_member(
        self,
        owner: &str,
        annotation: bool,
    ) -> Result<ScopedScriptMember, RsBlobSymbolReaderError> {
        let type_name =
            normalize_type(&self.type_name).map_err(|error| invalid_data(error.to_string()))?;
        Ok(ScopedScriptMember {
            owner: owner.to_owned(),
            name: self.name,
            type_name,
            flags: self.flags,
            binding: self.binding,
            value: String::new(),
            is_default: false,
            is_annotation: annotation,
        })
    }
}

fn read_property(
    reader: &mut BlobReader<'_, '_>,
) -> Result<PropertyDefinition, RsBlobSymbolReaderError> {
    let name = reader.read_name()?;
    let _hint = reader.read_string()?;
    let flags = reader.read_compressed_u32()?;
    let type_name = reader.read_name()?;
    let class_name = reader.read_name()?;
    let binding = reader.read_name()?;
    Ok(PropertyDefinition {
        name,
        class_name,
        type_name,
        flags,
        binding,
    })
}

fn require_type(requirements: &mut Vec<BlobDependencyRequirement>, name: &str) {
    if !name.trim().is_empty() {
        requirements.push(BlobDependencyRequirement {
            key: name.to_owned(),
            kind: BlobDependencyRequirementKind::Type,
        });
    }
}

fn add_function_symbol(
    symbols: &mut HashMap<String, (String, ScriptSymbolKind)>,
    scope: &str,
    name: &str,
    kind: ScriptSymbolKind,
) -> Result<(), RsBlobSymbolReaderError> {
    let scope = if scope.trim().is_empty() {
        "Global"
    } else {
        scope
    };
    add_symbol(symbols, kind, &["Functions", scope, name])
}

fn add_symbol(
    symbols: &mut HashMap<String, (String, ScriptSymbolKind)>,
    kind: ScriptSymbolKind,
    components: &[&str],
) -> Result<(), RsBlobSymbolReaderError> {
    let key = script_symbol_key(components)?;
    let folded = key.to_uppercase();
    let entry = symbols
        .entry(folded)
        .or_insert_with(|| (key, ScriptSymbolKind::NONE));
    entry.1 |= kind;
    Ok(())
}

#[derive(Debug)]
struct DefaultNode {
    key: String,
    value: String,
    children: Vec<DefaultNode>,
}

impl DefaultNode {
    fn to_script_default_node(&self) -> ScriptDefaultNode {
        ScriptDefaultNode {
            key: self.key.clone(),
            value: self.value.clone(),
            children: self
                .children
                .iter()
                .map(Self::to_script_default_node)
                .collect(),
        }
    }
}

fn read_default_value(
    reader: &mut BlobReader<'_, '_>,
    depth: usize,
) -> Result<DefaultNode, RsBlobSymbolReaderError> {
    if depth > MAXIMUM_DEFAULT_VALUE_DEPTH {
        return Err(invalid_data(
            "The precompiled.rsblob default-value tree is too deeply nested.",
        ));
    }
    let key = reader.read_name()?;
    let value = reader.read_string()?;
    let mut children = Vec::new();
    for _ in 0..reader.read_compressed_int32_count("nested default values")? {
        children.push(read_default_value(reader, depth + 1)?);
    }
    Ok(DefaultNode {
        key,
        value,
        children,
    })
}

fn serialize_dotnet_json<T: Serialize>(value: &T) -> Result<String, RsBlobSymbolReaderError> {
    let serialized =
        serde_json::to_string(value).map_err(|error| invalid_data(error.to_string()))?;
    let mut escaped = String::with_capacity(serialized.len());
    for character in serialized.chars() {
        if character > '\u{007E}' || matches!(character, '&' | '<' | '>' | '\'') {
            let scalar = character as u32;
            if scalar <= 0xFFFF {
                escaped.push_str(&format!("\\u{scalar:04X}"));
            } else {
                let adjusted = scalar - 0x1_0000;
                let high = 0xD800 + (adjusted >> 10);
                let low = 0xDC00 + (adjusted & 0x3FF);
                escaped.push_str(&format!("\\u{high:04X}\\u{low:04X}"));
            }
        } else {
            escaped.push(character);
        }
    }
    Ok(escaped)
}

fn ordinal_ignore_case_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    left.to_uppercase()
        .encode_utf16()
        .cmp(right.to_uppercase().encode_utf16())
}

struct BlobReader<'data, 'strings> {
    data: &'data [u8],
    limit: usize,
    strings: &'strings [String],
    position: usize,
}

impl<'data, 'strings> BlobReader<'data, 'strings> {
    fn new(
        data: &'data [u8],
        start: usize,
        limit: usize,
        strings: &'strings [String],
    ) -> Result<Self, RsBlobSymbolReaderError> {
        if start > limit || limit > data.len() {
            return Err(invalid_data(
                "The precompiled.rsblob contains invalid section bounds.",
            ));
        }
        Ok(Self {
            data,
            limit,
            strings,
            position: start,
        })
    }

    fn read_byte(&mut self) -> Result<u8, RsBlobSymbolReaderError> {
        self.ensure_available(1, "byte")?;
        let value = self.data[self.position];
        self.position += 1;
        Ok(value)
    }

    fn read_u32(&mut self) -> Result<u32, RsBlobSymbolReaderError> {
        self.ensure_available(4, "32-bit value")?;
        let bytes: [u8; 4] = self.data[self.position..self.position + 4]
            .try_into()
            .map_err(|_| {
                invalid_data("The precompiled.rsblob contains an invalid 32-bit value.")
            })?;
        self.position += 4;
        Ok(u32::from_le_bytes(bytes))
    }

    fn read_compressed_i32(&mut self) -> Result<i32, RsBlobSymbolReaderError> {
        let first = self.read_byte()?;
        let mut value = u32::from(first & 0x3F);
        if first & 0x40 != 0 {
            let mut next = self.read_byte()?;
            value |= u32::from(next & 0x7F) << 6;
            if next & 0x80 != 0 {
                next = self.read_byte()?;
                value |= u32::from(next & 0x7F) << 13;
                if next & 0x80 != 0 {
                    next = self.read_byte()?;
                    value |= u32::from(next & 0x7F) << 20;
                    if next & 0x80 != 0 {
                        next = self.read_byte()?;
                        value |= u32::from(next & 0x7F) << 27;
                    }
                }
            }
        }
        let signed = value as i32;
        Ok(if first & 0x80 != 0 {
            signed.wrapping_neg()
        } else {
            signed
        })
    }

    fn read_compressed_u32(&mut self) -> Result<u32, RsBlobSymbolReaderError> {
        Ok(self.read_compressed_i32()? as u32)
    }

    fn read_compressed_int32_count(
        &mut self,
        description: &str,
    ) -> Result<usize, RsBlobSymbolReaderError> {
        let count = self.read_compressed_i32()?;
        if count < 0 || count as usize > MAXIMUM_COLLECTION_COUNT {
            return Err(invalid_data(format!(
                "The precompiled.rsblob has an invalid {description} count ({count})."
            )));
        }
        Ok(count as usize)
    }

    fn read_compressed_u32_count(
        &mut self,
        description: &str,
        maximum: usize,
    ) -> Result<usize, RsBlobSymbolReaderError> {
        let count = self.read_compressed_u32()?;
        if count as u64 > maximum as u64 {
            return Err(invalid_data(format!(
                "The precompiled.rsblob has an invalid {description} count ({count})."
            )));
        }
        Ok(count as usize)
    }

    fn read_u32_count(&mut self, description: &str) -> Result<usize, RsBlobSymbolReaderError> {
        let count = self.read_u32()?;
        if count as u64 > MAXIMUM_COLLECTION_COUNT as u64 {
            return Err(invalid_data(format!(
                "The precompiled.rsblob has an invalid {description} count ({count})."
            )));
        }
        Ok(count as usize)
    }

    fn read_name(&mut self) -> Result<String, RsBlobSymbolReaderError> {
        let index = self.read_compressed_u32()?;
        let value = self.strings.get(index as usize).ok_or_else(|| {
            invalid_data(format!(
                "The precompiled.rsblob references missing string-table entry {index}."
            ))
        })?;
        Ok(value.clone())
    }

    fn read_string(&mut self) -> Result<String, RsBlobSymbolReaderError> {
        let length = self.read_compressed_i32()?;
        if length <= 0 {
            let byte_length = length.checked_neg().ok_or_else(|| {
                invalid_data("The precompiled.rsblob contains an oversized string length.")
            })? as usize;
            self.read_encoded_string(byte_length, StringEncoding::Utf8)
        } else {
            let byte_length = (length as usize).checked_mul(2).ok_or_else(|| {
                invalid_data("The precompiled.rsblob contains an oversized string length.")
            })?;
            self.read_encoded_string(byte_length, StringEncoding::Utf16Le)
        }
    }

    fn skip(&mut self, count: usize, description: &str) -> Result<(), RsBlobSymbolReaderError> {
        self.ensure_available(count, description)?;
        self.position += count;
        Ok(())
    }

    fn read_encoded_string(
        &mut self,
        byte_length: usize,
        encoding: StringEncoding,
    ) -> Result<String, RsBlobSymbolReaderError> {
        if byte_length > MAXIMUM_STRING_BYTES {
            return Err(invalid_data(format!(
                "The precompiled.rsblob contains an oversized string ({byte_length} bytes)."
            )));
        }
        self.ensure_available(byte_length, "string")?;
        let bytes = &self.data[self.position..self.position + byte_length];
        let value = match encoding {
            StringEncoding::Utf8 => std::str::from_utf8(bytes)
                .map_err(|_| invalid_data("The precompiled.rsblob contains invalid UTF-8."))?
                .to_owned(),
            StringEncoding::Utf16Le => {
                if !byte_length.is_multiple_of(2) {
                    return Err(invalid_data(
                        "The precompiled.rsblob contains invalid UTF-16.",
                    ));
                }
                let units: Vec<u16> = bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
                    .collect();
                String::from_utf16(&units)
                    .map_err(|_| invalid_data("The precompiled.rsblob contains invalid UTF-16."))?
            }
        };
        self.position += byte_length;
        Ok(value)
    }

    fn ensure_available(
        &self,
        count: usize,
        description: &str,
    ) -> Result<(), RsBlobSymbolReaderError> {
        if self.position > self.limit || count > self.limit.saturating_sub(self.position) {
            return Err(invalid_data(format!(
                "The precompiled.rsblob ends inside a {description}."
            )));
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum StringEncoding {
    Utf8,
    Utf16Le,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static NEXT_TEST_DIRECTORY: AtomicU64 = AtomicU64::new(1);

    #[derive(Default)]
    struct BlobBuilder {
        bytes: Vec<u8>,
        names: Vec<String>,
        indices: HashMap<String, u32>,
    }

    impl BlobBuilder {
        fn new() -> Self {
            let mut value = Self::default();
            value.u32(1);
            value.string("pc");
            value.string("4.04");
            value.bytes.extend_from_slice(&[0; 8]);
            value.string("release");
            value
        }

        fn u8(&mut self, value: u8) {
            self.bytes.push(value);
        }

        fn u32(&mut self, value: u32) {
            self.bytes.extend_from_slice(&value.to_le_bytes());
        }

        fn compressed(&mut self, value: i32) {
            let negative = value < 0;
            let mut magnitude = value.unsigned_abs();
            let mut first = (magnitude & 0x3F) as u8;
            magnitude >>= 6;
            if magnitude != 0 {
                first |= 0x40;
            }
            if negative {
                first |= 0x80;
            }
            self.u8(first);
            while magnitude != 0 {
                let mut next = (magnitude & 0x7F) as u8;
                magnitude >>= 7;
                if magnitude != 0 {
                    next |= 0x80;
                }
                self.u8(next);
            }
        }

        fn count(&mut self, value: usize) {
            self.compressed(value as i32);
        }

        fn string(&mut self, value: &str) {
            self.compressed(-(value.len() as i32));
            self.bytes.extend_from_slice(value.as_bytes());
        }

        fn name(&mut self, value: &str) {
            let index = if let Some(index) = self.indices.get(value) {
                *index
            } else {
                let index = self.names.len() as u32;
                self.names.push(value.to_owned());
                self.indices.insert(value.to_owned(), index);
                index
            };
            self.compressed(index as i32);
        }

        fn property(
            &mut self,
            name: &str,
            type_name: &str,
            owner: &str,
            flags: u32,
            binding: &str,
        ) {
            self.name(name);
            self.string(""); // property hint
            self.compressed(flags as i32);
            self.name(type_name);
            self.name(owner);
            self.name(binding);
        }

        fn function(
            &mut self,
            name: &str,
            owner: &str,
            flags: u32,
            has_return: bool,
            bytecode: &[u8],
        ) {
            self.name(name);
            self.name(owner);
            self.compressed(flags as i32);
            self.u8(u8::from(has_return));
            if has_return {
                self.property("return", "Int32", owner, 0, "");
            }
            self.count(0); // parameters
            self.count(0); // locals
            self.compressed(bytecode.len() as i32);
            self.bytes.extend_from_slice(bytecode);
        }

        fn default_node(&mut self, key: &str, value: &str, children: &[(&str, &str)]) {
            self.name(key);
            self.string(value);
            self.count(children.len());
            for (child_key, child_value) in children {
                self.name(child_key);
                self.string(child_value);
                self.count(0);
            }
        }

        fn empty_definitions_and_imports(&mut self) {
            for _ in 0..12 {
                self.count(0);
            }
        }

        fn finish(mut self) -> Vec<u8> {
            let table_offset = self.bytes.len() as u32;
            let names = std::mem::take(&mut self.names);
            self.u32(names.len() as u32);
            for value in names {
                self.string(&value);
            }
            self.u32(table_offset);
            self.bytes
        }
    }

    fn empty_blob() -> Vec<u8> {
        let mut builder = BlobBuilder::new();
        builder.empty_definitions_and_imports();
        builder.finish()
    }

    fn temporary_directory() -> PathBuf {
        let sequence = NEXT_TEST_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "smr-rsblob-symbol-reader-{}-{timestamp}-{sequence}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn read(builder: BlobBuilder) -> RsBlobSymbolIndex {
        RsBlobSymbolReader::read_bytes(&builder.finish()).unwrap()
    }

    #[test]
    fn reads_empty_blob_header_and_all_empty_sections() {
        let index = RsBlobSymbolReader::read_bytes(&empty_blob()).unwrap();
        assert_eq!(index.format_version, 1);
        assert_eq!(index.build_platform, "pc");
        assert_eq!(index.build_version, "4.04");
        assert_eq!(index.build_configuration, "release");
        assert!(index.symbols.is_empty());
        assert!(index.dependencies.types.is_empty());
        assert!(index.dependencies.requirements.is_empty());
    }

    #[test]
    fn rejects_files_smaller_than_the_reference_header_minimum() {
        assert!(RsBlobSymbolReader::read_bytes(&[0; 19]).is_err());
    }

    #[test]
    fn rejects_zero_and_out_of_range_string_table_offsets() {
        let mut zero = empty_blob();
        let end = zero.len();
        zero[end - 4..].copy_from_slice(&0_u32.to_le_bytes());
        assert!(RsBlobSymbolReader::read_bytes(&zero).is_err());

        let mut beyond = empty_blob();
        let end = beyond.len();
        beyond[end - 4..].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(RsBlobSymbolReader::read_bytes(&beyond).is_err());
    }

    #[test]
    fn rejects_unsupported_format_versions() {
        let mut bytes = empty_blob();
        bytes[..4].copy_from_slice(&2_u32.to_le_bytes());
        assert!(RsBlobSymbolReader::read_bytes(&bytes)
            .unwrap_err()
            .to_string()
            .contains("expected version 1"));
    }

    #[test]
    fn rejects_negative_definition_array_counts() {
        let mut builder = BlobBuilder::new();
        builder.compressed(-1); // enum definitions
        let bytes = builder.finish();
        assert!(RsBlobSymbolReader::read_bytes(&bytes).is_err());
    }

    #[test]
    fn rejects_missing_string_table_entries() {
        let mut builder = BlobBuilder::new();
        builder.count(1); // enum definitions
        builder.compressed(999); // missing enum name index
        let bytes = builder.finish();
        assert!(RsBlobSymbolReader::read_bytes(&bytes).is_err());
    }

    #[test]
    fn indexes_enum_names_members_and_type_dependencies() {
        let mut builder = BlobBuilder::new();
        builder.count(1);
        builder.name("EArmorStyle");
        builder.count(2);
        builder.name("Light");
        builder.compressed(0);
        builder.name("Heavy");
        builder.compressed(3);
        for _ in 0..11 {
            builder.count(0);
        }
        let index = read(builder);
        assert!(index.symbols.iter().any(|symbol| {
            symbol.key == "Enums\\EArmorStyle" && symbol.kind == ScriptSymbolKind::ENUM_DEFINITION
        }));
        assert_eq!(index.dependencies.types, vec!["EArmorStyle"]);
        assert_eq!(index.dependencies.enums[0].members[1].value, 3);
    }

    #[test]
    fn indexes_struct_definitions_and_consumes_properties_and_defaults() {
        let mut builder = BlobBuilder::new();
        builder.count(0); // enums
        builder.count(1); // structs
        builder.name("SPoint");
        builder.compressed(0); // flags
        builder.count(1);
        builder.property("X", "Float", "SPoint", 0, "");
        builder.count(1);
        builder.name("X");
        builder.default_node("", "1.5", &[]);
        for _ in 0..10 {
            builder.count(0);
        }
        let index = read(builder);
        assert!(index.symbols.iter().any(|symbol| {
            symbol.key == "Types\\SPoint" && symbol.kind == ScriptSymbolKind::STRUCT_DEFINITION
        }));
        assert_eq!(index.dependencies.types, vec!["SPoint"]);
    }

    #[test]
    fn indexes_class_fields_methods_defaults_and_base_class_dependencies() {
        let mut builder = BlobBuilder::new();
        builder.count(0); // enums
        builder.count(0); // structs
        builder.count(1); // classes
        builder.name("Actor");
        builder.name("Entity");
        builder.name("");
        builder.u8(0); // not a state
        builder.compressed(0); // class flags
        builder.count(1);
        builder.property("Health", "Int32", "Actor", 0, "");
        builder.count(1);
        builder.function("GetHealth", "Actor", 0, false, &[1, 2]);
        builder.count(1);
        builder.name("Health");
        builder.default_node("", "100", &[]);
        for _ in 0..9 {
            builder.count(0);
        }
        let index = read(builder);
        assert!(index
            .dependencies
            .types
            .iter()
            .any(|value| value == "Actor"));
        assert!(index.dependencies.requirements.iter().any(|value| {
            value.key == "Entity" && value.kind == BlobDependencyRequirementKind::BaseClass
        }));
        assert!(index.symbols.iter().any(|symbol| {
            symbol.key == "Fields\\Actor\\Health"
                && symbol.kind == ScriptSymbolKind::FIELD_DEFINITION
                && symbol
                    .member
                    .as_ref()
                    .is_some_and(|member| member.type_name == "int")
        }));
        assert!(index.symbols.iter().any(|symbol| {
            symbol.key == "Defaults\\Actor\\Health"
                && symbol.kind == ScriptSymbolKind::FIELD_DEFAULT
                && symbol
                    .member
                    .as_ref()
                    .is_some_and(|member| member.value == "100")
        }));
        assert!(index.symbols.iter().any(|symbol| {
            symbol.key == "Functions\\Actor\\GetHealth"
                && symbol.kind == ScriptSymbolKind::CLASS_FUNCTION
        }));
    }

    #[test]
    fn state_classes_use_state_machine_scope_and_are_not_global_types() {
        let mut builder = BlobBuilder::new();
        builder.count(0);
        builder.count(0);
        builder.count(1);
        builder.name("Idle");
        builder.name("Actor");
        builder.name("Player");
        builder.u8(1);
        builder.compressed(0);
        builder.count(1);
        builder.property("Speed", "Float", "Idle", 0, "");
        builder.count(0);
        builder.count(0);
        for _ in 0..9 {
            builder.count(0);
        }
        let index = read(builder);
        assert!(index
            .symbols
            .iter()
            .any(|symbol| { symbol.key == "Fields\\PlayerStateIdle\\Speed" }));
        assert!(index.dependencies.types.is_empty());
        assert!(index.dependencies.requirements.is_empty());
    }

    #[test]
    fn skips_class_properties_with_the_compiled_exclusion_flag() {
        let mut builder = BlobBuilder::new();
        builder.count(0);
        builder.count(0);
        builder.count(1);
        builder.name("Actor");
        builder.name("");
        builder.name("");
        builder.u8(0);
        builder.compressed(0);
        builder.count(1);
        builder.property("Hidden", "Int32", "Actor", 0x4000, "");
        builder.count(0);
        builder.count(0);
        for _ in 0..9 {
            builder.count(0);
        }
        let index = read(builder);
        assert!(!index
            .symbols
            .iter()
            .any(|symbol| symbol.key == "Fields\\Actor\\Hidden"));
    }

    #[test]
    fn detects_external_class_methods_from_import_and_native_empty_body_flags() {
        let mut builder = BlobBuilder::new();
        builder.count(0);
        builder.count(0);
        builder.count(1);
        builder.name("Actor");
        builder.name("");
        builder.name("");
        builder.u8(0);
        builder.compressed(0);
        builder.count(0);
        builder.count(2);
        builder.function("Imported", "Actor", FUNCTION_IMPORT, false, &[0xAA]);
        builder.function("Native", "Actor", FUNCTION_NATIVE, false, &[]);
        builder.count(0);
        for _ in 0..9 {
            builder.count(0);
        }
        let index = read(builder);
        for name in ["Imported", "Native"] {
            assert!(index.symbols.iter().any(|symbol| {
                symbol.key == format!("Functions\\Actor\\{name}")
                    && symbol.kind == ScriptSymbolKind::EXTERNAL_FUNCTION
            }));
        }
    }

    #[test]
    fn global_function_imports_are_external_but_ordinary_globals_are_providers() {
        let mut builder = BlobBuilder::new();
        for _ in 0..3 {
            builder.count(0);
        }
        builder.count(2); // global functions
        builder.function("NativeGlobal", "", FUNCTION_IMPORT, false, &[]);
        builder.function("LocalGlobal", "", 0, false, &[1]);
        for _ in 0..8 {
            builder.count(0);
        }
        let index = read(builder);
        assert!(index.symbols.iter().any(|symbol| {
            symbol.key == "Functions\\Global\\NativeGlobal"
                && symbol.kind == ScriptSymbolKind::EXTERNAL_FUNCTION
        }));
        assert!(index.symbols.iter().any(|symbol| {
            symbol.key == "Functions\\Global\\LocalGlobal"
                && symbol.kind == ScriptSymbolKind::GLOBAL_FUNCTION
        }));
    }

    #[test]
    fn replacement_and_wrapped_functions_create_function_requirements() {
        let mut builder = BlobBuilder::new();
        for _ in 0..5 {
            builder.count(0);
        }
        builder.count(1); // class replacements
        builder.function("Replace", "Actor", 0, false, &[]);
        builder.count(0); // added functions
        builder.count(1); // wrapped functions
        builder.function("Wrap", "Actor", 0, false, &[]);
        builder.count(0); // added properties
        for _ in 0..3 {
            builder.count(0);
        }
        let index = read(builder);
        assert!(index.dependencies.requirements.iter().any(|value| {
            value.key == "Functions\\Actor\\Replace"
                && value.kind == BlobDependencyRequirementKind::Function
        }));
        assert!(index.dependencies.requirements.iter().any(|value| {
            value.key == "Functions\\Actor\\Wrap"
                && value.kind == BlobDependencyRequirementKind::Function
        }));
    }

    #[test]
    fn added_functions_require_their_non_global_scope_type() {
        let mut builder = BlobBuilder::new();
        for _ in 0..6 {
            builder.count(0);
        }
        builder.count(1); // added functions
        builder.function("OnAdded", "Actor", 0, false, &[]);
        builder.count(0); // wrapped
        builder.count(0); // added properties
        for _ in 0..3 {
            builder.count(0);
        }
        let index = read(builder);
        assert!(index.dependencies.requirements.iter().any(|value| {
            value.key == "Actor" && value.kind == BlobDependencyRequirementKind::Type
        }));
    }

    #[test]
    fn added_properties_become_added_field_symbols_and_require_the_owner_type() {
        let mut builder = BlobBuilder::new();
        for _ in 0..8 {
            builder.count(0);
        }
        builder.count(1);
        builder.property("Extra", "Float", "Actor", 7, "binding");
        for _ in 0..3 {
            builder.count(0);
        }
        let index = read(builder);
        assert!(index.symbols.iter().any(|symbol| {
            symbol.key == "Fields\\Actor\\Extra"
                && symbol.kind == ScriptSymbolKind::ADDED_FIELD
                && symbol
                    .member
                    .as_ref()
                    .is_some_and(|member| member.is_annotation)
        }));
        assert!(index.dependencies.requirements.iter().any(|value| {
            value.key == "Actor" && value.kind == BlobDependencyRequirementKind::Type
        }));
    }

    #[test]
    fn imported_type_references_are_recorded_and_other_import_sections_are_consumed() {
        let mut builder = BlobBuilder::new();
        for _ in 0..9 {
            builder.count(0);
        }
        builder.count(1);
        builder.name("ImportedType");
        builder.compressed(3);
        builder.count(1);
        builder.name("ImportedProperty");
        builder.compressed(4);
        builder.compressed(5);
        builder.count(1);
        builder.name("ImportedFunction");
        builder.compressed(6);
        let index = read(builder);
        assert!(index.dependencies.requirements.iter().any(|value| {
            value.key == "ImportedType" && value.kind == BlobDependencyRequirementKind::Type
        }));
    }

    #[test]
    fn nested_named_default_children_are_indexed_as_individual_members() {
        let mut builder = BlobBuilder::new();
        builder.count(0);
        builder.count(0);
        builder.count(1);
        builder.name("Actor");
        builder.name("");
        builder.name("");
        builder.u8(0);
        builder.compressed(0);
        builder.count(0);
        builder.count(0);
        builder.count(1);
        builder.name("Transform");
        builder.name("");
        builder.string("");
        builder.count(2);
        builder.name("Position");
        builder.string("");
        builder.count(0);
        builder.name("Rotation");
        builder.string("");
        builder.count(0);
        for _ in 0..9 {
            builder.count(0);
        }
        let index = read(builder);
        assert!(index
            .symbols
            .iter()
            .any(|symbol| { symbol.key == "Defaults\\Actor\\Transform.Position" }));
        assert!(index
            .symbols
            .iter()
            .any(|symbol| { symbol.key == "Defaults\\Actor\\Transform.Rotation" }));
    }

    #[test]
    fn default_tree_with_an_unnamed_child_is_preserved_as_dotnet_json() {
        let mut builder = BlobBuilder::new();
        builder.count(0);
        builder.count(0);
        builder.count(1);
        builder.name("Actor");
        builder.name("");
        builder.name("");
        builder.u8(0);
        builder.compressed(0);
        builder.count(0);
        builder.count(0);
        builder.count(1);
        builder.name("Payload");
        builder.name("");
        builder.string("root");
        builder.count(1);
        builder.name("");
        builder.string("child");
        builder.count(0);
        for _ in 0..9 {
            builder.count(0);
        }
        let index = read(builder);
        let member = index
            .symbols
            .iter()
            .find(|symbol| symbol.key == "Defaults\\Actor\\Payload")
            .and_then(|symbol| symbol.member.as_ref())
            .unwrap();
        assert_eq!(
            member.value,
            r#"{"Key":"","Value":"root","Children":[{"Key":"","Value":"child","Children":[]}]}"#
        );
    }

    #[test]
    fn rejects_default_trees_deeper_than_the_reference_limit() {
        let mut builder = BlobBuilder::new();
        builder.count(0);
        builder.count(0);
        builder.count(1);
        builder.name("Actor");
        builder.name("");
        builder.name("");
        builder.u8(0);
        builder.compressed(0);
        builder.count(0);
        builder.count(0);
        builder.count(1);
        builder.name("Deep");
        fn deep(builder: &mut BlobBuilder, depth: usize) {
            builder.name("");
            builder.string("");
            builder.count(if depth < 66 { 1 } else { 0 });
            if depth < 66 {
                deep(builder, depth + 1);
            }
        }
        deep(&mut builder, 0);
        for _ in 0..9 {
            builder.count(0);
        }
        assert!(RsBlobSymbolReader::read_bytes(&builder.finish()).is_err());
    }

    #[test]
    fn compressed_reader_uses_signed_values_and_checks_count_limits() {
        let bytes = [0x85_u8]; // -5
        let mut reader = BlobReader::new(&bytes, 0, bytes.len(), &[]).unwrap();
        assert_eq!(reader.read_compressed_i32().unwrap(), -5);

        let mut builder = BlobBuilder::default();
        builder.compressed(1_000_001);
        let bytes = builder.bytes;
        let mut reader = BlobReader::new(&bytes, 0, bytes.len(), &[]).unwrap();
        assert!(reader.read_compressed_int32_count("test count").is_err());
    }

    #[test]
    fn rejects_invalid_utf8_and_utf16_strings() {
        let utf8 = [0x81_u8, 0xFF]; // -1 byte, invalid UTF-8 payload
        let mut reader = BlobReader::new(&utf8, 0, utf8.len(), &[]).unwrap();
        assert!(reader.read_string().is_err());

        let utf16 = [0x01_u8, 0x00, 0xD8]; // one UTF-16 code unit: unpaired high surrogate
        let mut reader = BlobReader::new(&utf16, 0, utf16.len(), &[]).unwrap();
        assert!(reader.read_string().is_err());
    }

    #[test]
    fn rejects_oversized_strings_before_reading_the_payload() {
        let mut bytes = Vec::new();
        let mut builder = BlobBuilder::default();
        builder.compressed(-((MAXIMUM_STRING_BYTES as i32) + 1));
        bytes.extend_from_slice(&builder.bytes);
        let mut reader = BlobReader::new(&bytes, 0, bytes.len(), &[]).unwrap();
        assert!(reader.read_string().is_err());
    }

    #[test]
    fn preserves_negative_enum_member_values() {
        let mut builder = BlobBuilder::new();
        builder.count(1);
        builder.name("EState");
        builder.count(1);
        builder.name("Invalid");
        builder.compressed(-1);
        for _ in 0..11 {
            builder.count(0);
        }
        let index = read(builder);
        assert_eq!(index.dependencies.enums[0].members[0].value, -1);
    }

    #[test]
    fn cached_reader_reuses_the_parsed_symbol_index() {
        let root = temporary_directory();
        let source = root.join("precompiled.rsblob");
        fs::write(&source, empty_blob()).unwrap();
        let cache = RsBlobSymbolCache::new(root.join("cache")).unwrap();
        let first = RsBlobSymbolReader::read_cached(&source, &cache).unwrap();
        let second = RsBlobSymbolReader::read_cached(&source, &cache).unwrap();
        assert!(!first.cache_hit);
        assert!(second.cache_hit);
        assert_eq!(first.symbols, second.symbols);
        assert_eq!(first.dependencies, second.dependencies);
    }

    #[test]
    fn rejects_an_empty_path() {
        assert!(RsBlobSymbolReader::read("").is_err());
    }

    #[test]
    fn symbol_components_are_escaped_and_case_insensitive_duplicates_merge_flags() {
        let mut symbols = HashMap::new();
        add_symbol(
            &mut symbols,
            ScriptSymbolKind::GLOBAL_FUNCTION,
            &["Functions", "Actor/State", "Run%Now"],
        )
        .unwrap();
        add_symbol(
            &mut symbols,
            ScriptSymbolKind::WRAPPED_FUNCTION,
            &["functions", "actor/state", "run%now"],
        )
        .unwrap();
        let (key, kind) = symbols.values().next().unwrap();
        assert_eq!(key, "Functions\\Actor%2FState\\Run%25Now");
        assert_eq!(
            *kind,
            ScriptSymbolKind::GLOBAL_FUNCTION | ScriptSymbolKind::WRAPPED_FUNCTION
        );
    }
}
