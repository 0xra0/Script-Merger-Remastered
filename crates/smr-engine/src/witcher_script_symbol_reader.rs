//! Token-based WitcherScript symbol discovery.
//!
//! The reader intentionally does not require the whole source file to parse.
//! It scans class/state scopes and function declarations, then asks the
//! existing compiler parser to project only individual field/default
//! fragments. This mirrors `WitcherScriptSymbolReader.cs` and keeps conflict
//! discovery useful for scripts containing syntax outside the compiler port.

use crate::scoped_script_member::{ScopedScriptMember, ScopedScriptMemberError};
use crate::script_symbols::{
    script_symbol_function_key, script_symbol_key, ScriptSymbolKeyError, ScriptSymbolKind,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fmt;
use std::fs;
use std::io;
use std::path::Path;
use wscompiler_core::ast::{ClassDecl, Item};
use wscompiler_core::lexer::ScriptSyntaxException;
use wscompiler_core::parser::Parser;

const MERGE_OPERATORS: &[&str] = &[
    ">>>=", "<<=", ">>=", "&&=", "||=", "**=", ">>>", "===", "!==", "++", "--", "+=", "-=", "*=",
    "/=", "%=", "&=", "|=", "^=", "&&", "||", "==", "!=", "<=", ">=", "<<", ">>", "**", "<>",
];

/// One function or scoped-member symbol found in a WitcherScript source file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct WitcherScriptFunctionSymbol {
    pub key: String,
    pub kind: ScriptSymbolKind,
    pub definition_fingerprint: Option<String>,
    pub is_vanilla_equivalent: bool,
    pub member: Option<ScopedScriptMember>,
}

/// Controls the optional side products of a source scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WitcherScriptSymbolReadOptions {
    pub include_members: bool,
    pub collect_declared_types: bool,
    pub collect_type_parents: bool,
}

impl Default for WitcherScriptSymbolReadOptions {
    fn default() -> Self {
        Self {
            include_members: true,
            collect_declared_types: false,
            collect_type_parents: false,
        }
    }
}

/// Result plus optional source-index facts that the C# API writes to caller
/// supplied collections.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct WitcherScriptSymbolReadResult {
    pub symbols: Vec<WitcherScriptFunctionSymbol>,
    pub declared_types: Vec<String>,
    pub type_parents: Vec<(String, String)>,
    pub member_warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WitcherScriptSymbolReaderError {
    InvalidPath(String),
    Io(String),
    InvalidEncoding(String),
    InvalidData(String),
    Member(String),
}

impl fmt::Display for WitcherScriptSymbolReaderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidPath(message)
            | Self::Io(message)
            | Self::InvalidEncoding(message)
            | Self::InvalidData(message)
            | Self::Member(message) => f.write_str(message),
        }
    }
}

impl Error for WitcherScriptSymbolReaderError {}

impl From<io::Error> for WitcherScriptSymbolReaderError {
    fn from(value: io::Error) -> Self {
        Self::Io(value.to_string())
    }
}

impl From<ScriptSymbolKeyError> for WitcherScriptSymbolReaderError {
    fn from(value: ScriptSymbolKeyError) -> Self {
        Self::InvalidData(value.to_string())
    }
}

impl From<ScopedScriptMemberError> for WitcherScriptSymbolReaderError {
    fn from(value: ScopedScriptMemberError) -> Self {
        Self::Member(value.to_string())
    }
}

/// Reads function declarations and optional scoped fields/defaults.
pub struct WitcherScriptSymbolReader;

impl WitcherScriptSymbolReader {
    pub fn read(
        path: impl AsRef<Path>,
        options: WitcherScriptSymbolReadOptions,
    ) -> Result<WitcherScriptSymbolReadResult, WitcherScriptSymbolReaderError> {
        let path = path.as_ref();
        if path.as_os_str().is_empty() || path.to_string_lossy().trim().is_empty() {
            return Err(WitcherScriptSymbolReaderError::InvalidPath(
                "A WitcherScript path is required.".to_owned(),
            ));
        }
        let data = fs::read(path)?;
        let label = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned());
        Self::read_bytes(&data, &label, options)
    }

    pub fn read_bytes(
        data: &[u8],
        path_label: &str,
        options: WitcherScriptSymbolReadOptions,
    ) -> Result<WitcherScriptSymbolReadResult, WitcherScriptSymbolReaderError> {
        let text = decode(data)?;
        Self::read_text(&text, path_label, options)
    }

    pub fn read_text(
        text: &str,
        path_label: &str,
        options: WitcherScriptSymbolReadOptions,
    ) -> Result<WitcherScriptSymbolReadResult, WitcherScriptSymbolReaderError> {
        let tokens = tokenize(text, false)?;
        let declared_types = if options.collect_declared_types {
            collect_declared_types(&tokens)
        } else {
            Vec::new()
        };
        let mut scan = SymbolScan::new(&tokens, path_label, options);
        let symbols = scan.run()?;
        Ok(WitcherScriptSymbolReadResult {
            symbols,
            declared_types,
            type_parents: scan.type_parents,
            member_warnings: scan.member_warnings,
        })
    }

    /// Marks ordinary unannotated definitions as unchanged when their
    /// fingerprints match vanilla. Scoped members compare with inherited type
    /// information in both directions; annotations always remain changes.
    pub fn mark_vanilla_equivalent(
        mod_symbols: &[WitcherScriptFunctionSymbol],
        vanilla_symbols: &[WitcherScriptFunctionSymbol],
    ) -> Result<Vec<WitcherScriptFunctionSymbol>, WitcherScriptSymbolReaderError> {
        let mut vanilla_by_key = HashMap::<String, &WitcherScriptFunctionSymbol>::new();
        for symbol in vanilla_symbols {
            let key = symbol.key.to_uppercase();
            if vanilla_by_key.insert(key, symbol).is_some() {
                return Err(WitcherScriptSymbolReaderError::InvalidData(
                    "Vanilla symbol keys must be unique (case-insensitive).".to_owned(),
                ));
            }
        }

        let mut result = Vec::with_capacity(mod_symbols.len());
        for symbol in mod_symbols {
            let mut value = symbol.clone();
            value.is_vanilla_equivalent = if let Some(member) = symbol.member.as_ref() {
                if member.is_annotation {
                    false
                } else if let Some(original) = vanilla_by_key.get(&symbol.key.to_uppercase()) {
                    if let Some(vanilla_member) = original.member.as_ref() {
                        member.fingerprint(Some(&vanilla_member.type_name))?
                            == vanilla_member.fingerprint(Some(&member.type_name))?
                    } else {
                        false
                    }
                } else {
                    false
                }
            } else if is_fingerprintable_ordinary_definition(symbol) {
                vanilla_by_key
                    .get(&symbol.key.to_uppercase())
                    .is_some_and(|vanilla| {
                        symbol.definition_fingerprint == vanilla.definition_fingerprint
                    })
            } else {
                false
            };
            result.push(value);
        }
        Ok(result)
    }

    /// Compares two source files after removing whitespace/comments and
    /// grouping compound operators. Malformed or unreadable files compare false.
    pub fn have_equivalent_code(
        first_path: impl AsRef<Path>,
        second_path: impl AsRef<Path>,
    ) -> bool {
        let first = match fs::read(first_path).and_then(|bytes| {
            decode(&bytes).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
        }) {
            Ok(text) => text,
            Err(_) => return false,
        };
        let second = match fs::read(second_path).and_then(|bytes| {
            decode(&bytes).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
        }) {
            Ok(text) => text,
            Err(_) => return false,
        };
        match (tokenize(&first, true), tokenize(&second, true)) {
            (Ok(left), Ok(right)) => left == right,
            _ => false,
        }
    }
}

fn is_fingerprintable_ordinary_definition(symbol: &WitcherScriptFunctionSymbol) -> bool {
    symbol
        .definition_fingerprint
        .as_ref()
        .is_some_and(|value| !value.trim().is_empty())
        && (symbol.kind == ScriptSymbolKind::CLASS_FUNCTION
            || symbol.kind == ScriptSymbolKind::GLOBAL_FUNCTION)
}

fn decode(data: &[u8]) -> Result<String, WitcherScriptSymbolReaderError> {
    if data.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return std::str::from_utf8(&data[3..])
            .map(str::to_owned)
            .map_err(|_| {
                WitcherScriptSymbolReaderError::InvalidEncoding(
                    "The WitcherScript file contains invalid UTF-8.".to_owned(),
                )
            });
    }
    if data.starts_with(&[0xFF, 0xFE]) {
        return decode_utf16(&data[2..], true);
    }
    if data.starts_with(&[0xFE, 0xFF]) {
        return decode_utf16(&data[2..], false);
    }
    std::str::from_utf8(data).map(str::to_owned).map_err(|_| {
        WitcherScriptSymbolReaderError::InvalidEncoding(
            "The WitcherScript file contains invalid UTF-8.".to_owned(),
        )
    })
}

fn decode_utf16(
    data: &[u8],
    little_endian: bool,
) -> Result<String, WitcherScriptSymbolReaderError> {
    if data.len() % 2 != 0 {
        return Err(WitcherScriptSymbolReaderError::InvalidEncoding(
            "The WitcherScript file contains invalid UTF-16.".to_owned(),
        ));
    }
    let units: Vec<u16> = data
        .chunks_exact(2)
        .map(|chunk| {
            if little_endian {
                u16::from_le_bytes([chunk[0], chunk[1]])
            } else {
                u16::from_be_bytes([chunk[0], chunk[1]])
            }
        })
        .collect();
    String::from_utf16(&units).map_err(|_| {
        WitcherScriptSymbolReaderError::InvalidEncoding(
            "The WitcherScript file contains invalid UTF-16.".to_owned(),
        )
    })
}

fn collect_declared_types(tokens: &[LexToken]) -> Vec<String> {
    let mut values = Vec::new();
    let mut seen = HashSet::new();
    for index in 0..tokens.len().saturating_sub(1) {
        let is_type_keyword = ["class", "struct", "enum"]
            .iter()
            .any(|keyword| tokens[index].text.eq_ignore_ascii_case(keyword));
        if is_type_keyword && is_identifier(&tokens[index + 1].text) {
            let name = tokens[index + 1].text.clone();
            if seen.insert(name.to_uppercase()) {
                values.push(name);
            }
        }
    }
    values
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct LexToken {
    text: String,
}

#[derive(Debug, Clone)]
struct ScopeFrame {
    name: String,
    brace_depth: usize,
}

#[derive(Debug, Clone)]
struct SymbolDefinition {
    key: String,
    kind: ScriptSymbolKind,
    fingerprint: Option<String>,
    count: usize,
}

#[derive(Debug, Default)]
struct SymbolMap {
    values: Vec<SymbolDefinition>,
    indices: HashMap<String, usize>,
}

impl SymbolMap {
    fn insert(&mut self, key: String, kind: ScriptSymbolKind, fingerprint: Option<String>) {
        let folded = key.to_uppercase();
        if let Some(index) = self.indices.get(&folded).copied() {
            let existing = &mut self.values[index];
            existing.kind |= kind;
            existing.fingerprint = None;
            existing.count += 1;
        } else {
            self.indices.insert(folded, self.values.len());
            self.values.push(SymbolDefinition {
                key,
                kind,
                fingerprint,
                count: 1,
            });
        }
    }
}

#[derive(Debug, Default)]
struct MemberMap {
    values: Vec<ScopedScriptMember>,
    indices: HashMap<String, usize>,
}

impl MemberMap {
    fn insert(&mut self, member: ScopedScriptMember) -> Result<(), WitcherScriptSymbolReaderError> {
        let key = member.key()?;
        let folded = key.to_uppercase();
        if let Some(index) = self.indices.get(&folded).copied() {
            self.values[index] = member;
        } else {
            self.indices.insert(folded, self.values.len());
            self.values.push(member);
        }
        Ok(())
    }

    fn get(&self, key: &str) -> Option<&ScopedScriptMember> {
        self.indices
            .get(&key.to_uppercase())
            .and_then(|index| self.values.get(*index))
    }
}

struct SymbolScan<'a> {
    tokens: &'a [LexToken],
    path_label: &'a str,
    options: WitcherScriptSymbolReadOptions,
    symbols: SymbolMap,
    members: MemberMap,
    scopes: Vec<ScopeFrame>,
    index: usize,
    brace_depth: usize,
    pending_scope: Option<String>,
    annotation_scope: Option<String>,
    annotation_kind: Option<ScriptSymbolKind>,
    member_warnings: Vec<String>,
    type_parents: Vec<(String, String)>,
    type_parent_indices: HashMap<String, usize>,
}

impl<'a> SymbolScan<'a> {
    fn new(
        tokens: &'a [LexToken],
        path_label: &'a str,
        options: WitcherScriptSymbolReadOptions,
    ) -> Self {
        Self {
            tokens,
            path_label,
            options,
            symbols: SymbolMap::default(),
            members: MemberMap::default(),
            scopes: Vec::new(),
            index: 0,
            brace_depth: 0,
            pending_scope: None,
            annotation_scope: None,
            annotation_kind: None,
            member_warnings: Vec::new(),
            type_parents: Vec::new(),
            type_parent_indices: HashMap::new(),
        }
    }

    fn run(&mut self) -> Result<Vec<WitcherScriptFunctionSymbol>, WitcherScriptSymbolReaderError> {
        while self.index < self.tokens.len() {
            self.read_token()?;
            self.index += 1;
        }
        self.results()
    }

    fn read_token(&mut self) -> Result<(), WitcherScriptSymbolReaderError> {
        let token = self.tokens[self.index].text.clone();
        match token.as_str() {
            "{" => {
                self.open_brace();
                return Ok(());
            }
            "}" => {
                self.close_brace();
                return Ok(());
            }
            ";" => {
                self.pending_scope = None;
                self.clear_annotation();
                return Ok(());
            }
            _ => {}
        }

        if token == "@" && self.index + 1 < self.tokens.len() {
            self.read_annotation()?;
        } else if !self.try_read_class_header(&token)
            && !self.try_read_state_header(&token)
            && !self.try_read_member(&token)?
        {
            self.try_record_function(&token)?;
        }
        Ok(())
    }

    fn clear_annotation(&mut self) {
        self.annotation_scope = None;
        self.annotation_kind = None;
    }

    fn open_brace(&mut self) {
        self.brace_depth += 1;
        if self
            .pending_scope
            .as_ref()
            .is_some_and(|scope| !scope.trim().is_empty())
        {
            self.scopes.push(ScopeFrame {
                name: self.pending_scope.take().unwrap_or_default(),
                brace_depth: self.brace_depth,
            });
        }
    }

    fn close_brace(&mut self) {
        if self
            .scopes
            .last()
            .is_some_and(|scope| scope.brace_depth == self.brace_depth)
        {
            self.scopes.pop();
        }
        self.brace_depth = self.brace_depth.saturating_sub(1);
        self.clear_annotation();
    }

    fn read_annotation(&mut self) -> Result<(), WitcherScriptSymbolReaderError> {
        if self.options.include_members
            && self.tokens[self.index + 1]
                .text
                .eq_ignore_ascii_case("addField")
            && self.try_read_added_field()?
        {
            return Ok(());
        }

        self.index += 1;
        let annotation = self.tokens[self.index].text.clone();
        if !is_function_annotation(&annotation) {
            self.clear_annotation();
            return Ok(());
        }

        self.annotation_scope = Some("Global".to_owned());
        self.annotation_kind = Some(annotation_kind(&annotation, "Global"));
        if self.index + 1 < self.tokens.len() && self.tokens[self.index + 1].text == "(" {
            self.read_annotation_scope(&annotation);
        }
        Ok(())
    }

    fn read_annotation_scope(&mut self, annotation: &str) {
        self.index += 2;
        if self.index < self.tokens.len() && is_identifier(&self.tokens[self.index].text) {
            let scope = self.tokens[self.index].text.clone();
            self.annotation_kind = Some(annotation_kind(annotation, &scope));
            self.annotation_scope = Some(scope);
        }
        while self.index + 1 < self.tokens.len() && self.tokens[self.index + 1].text != ")" {
            self.index += 1;
        }
        if self.index + 1 < self.tokens.len() {
            self.index += 1;
        }
    }

    fn try_read_added_field(&mut self) -> Result<bool, WitcherScriptSymbolReaderError> {
        let mut end = self.index;
        while end < self.tokens.len() && self.tokens[end].text != ";" {
            end += 1;
        }
        if end == self.tokens.len() {
            return Ok(false);
        }

        let fragment = join_tokens(self.tokens, self.index, end);
        match Parser::parse_source(&fragment, false) {
            Ok(parsed) => {
                if parsed.len() != 1 {
                    return Err(WitcherScriptSymbolReaderError::InvalidData(
                        "An @addField declaration did not produce exactly one field.".to_owned(),
                    ));
                }
                let field = match parsed.into_iter().next().unwrap() {
                    Item::FieldItem(field) => field,
                    _ => {
                        return Err(WitcherScriptSymbolReaderError::InvalidData(
                            "An @addField declaration did not produce a field item.".to_owned(),
                        ));
                    }
                };
                let owner = field
                    .annotation
                    .as_ref()
                    .and_then(|annotation| annotation.class.clone())
                    .ok_or_else(|| {
                        WitcherScriptSymbolReaderError::InvalidData(
                            "An @addField declaration has no target class.".to_owned(),
                        )
                    })?;
                let mut declaration = ClassDecl::default();
                declaration.name = owner;
                declaration.fields.push(field);
                for member in ScopedScriptMember::from_class(&declaration, None)? {
                    self.members.insert(member)?;
                }
            }
            Err(_syntax_error) => {
                // The C# reader deliberately ignores syntax errors in this
                // special annotation path and still consumes the declaration.
            }
        }
        self.index = end;
        Ok(true)
    }

    fn try_read_class_header(&mut self, token: &str) -> bool {
        if !token.eq_ignore_ascii_case("class")
            || self.index + 1 >= self.tokens.len()
            || !is_identifier(&self.tokens[self.index + 1].text)
        {
            return false;
        }
        let name = self.tokens[self.index + 1].text.clone();
        self.pending_scope = Some(name.clone());
        if self.options.collect_type_parents
            && self.index + 3 < self.tokens.len()
            && self.tokens[self.index + 2]
                .text
                .eq_ignore_ascii_case("extends")
        {
            let parent = self.tokens[self.index + 3].text.clone();
            self.set_type_parent(name, parent);
        }
        self.clear_annotation();
        true
    }

    fn try_read_state_header(&mut self, token: &str) -> bool {
        let is_state_header = token.eq_ignore_ascii_case("state")
            && self.index + 3 < self.tokens.len()
            && is_identifier(&self.tokens[self.index + 1].text)
            && self.tokens[self.index + 2].text.eq_ignore_ascii_case("in")
            && is_identifier(&self.tokens[self.index + 3].text);
        if !is_state_header {
            return false;
        }
        self.pending_scope = Some(format!(
            "{}State{}",
            self.tokens[self.index + 3].text,
            self.tokens[self.index + 1].text
        ));
        self.clear_annotation();
        true
    }

    fn set_type_parent(&mut self, name: String, parent: String) {
        let folded = name.to_uppercase();
        if let Some(index) = self.type_parent_indices.get(&folded).copied() {
            self.type_parents[index].1 = parent;
        } else {
            self.type_parent_indices
                .insert(folded, self.type_parents.len());
            self.type_parents.push((name, parent));
        }
    }

    fn try_read_member(&mut self, token: &str) -> Result<bool, WitcherScriptSymbolReaderError> {
        if !self.options.include_members
            || self.scopes.is_empty()
            || self.scopes.last().unwrap().brace_depth != self.brace_depth
            || !matches!(token, "var" | "autobind" | "default" | "defaults")
        {
            return Ok(false);
        }

        let mut start = self.index;
        let end = if matches!(token, "var" | "autobind") {
            start = declaration_start(self.tokens, self.index);
            declaration_end(self.tokens, self.index)
        } else if token == "defaults"
            && self.index + 1 < self.tokens.len()
            && self.tokens[self.index + 1].text == "{"
        {
            defaults_block_end(self.tokens, self.index + 2)
        } else {
            declaration_end(self.tokens, self.index)
        };

        if end >= self.tokens.len() {
            return Ok(false);
        }
        let fragment = join_tokens(self.tokens, start, end);
        self.add_members(&fragment)?;
        self.index = end;
        Ok(true)
    }

    fn add_members(&mut self, fragment: &str) -> Result<(), WitcherScriptSymbolReaderError> {
        let source = format!("class ScopedMember {{ {fragment} }}");
        let parsed = match Parser::parse_source(&source, false) {
            Ok(parsed) => parsed,
            Err(error) => {
                self.member_warnings.push(format!(
                    "{}: a field or default declaration could not be checked ({}).",
                    self.path_label, error.message
                ));
                return Ok(());
            }
        };
        if parsed.len() != 1 {
            return Err(WitcherScriptSymbolReaderError::InvalidData(
                "A scoped-member fragment did not produce exactly one class.".to_owned(),
            ));
        }
        let declaration = match parsed.into_iter().next().unwrap() {
            Item::ClassItem(declaration) => declaration,
            _ => {
                return Err(WitcherScriptSymbolReaderError::InvalidData(
                    "A scoped-member fragment did not produce a class item.".to_owned(),
                ));
            }
        };
        let scope = self.scopes.last().unwrap().name.as_str();
        for member in ScopedScriptMember::from_class(&declaration, Some(scope))? {
            self.members.insert(member)?;
        }
        Ok(())
    }

    fn try_record_function(&mut self, token: &str) -> Result<(), WitcherScriptSymbolReaderError> {
        let is_function = (token.eq_ignore_ascii_case("function")
            || token.eq_ignore_ascii_case("event"))
            && self.index + 1 < self.tokens.len()
            && is_identifier(&self.tokens[self.index + 1].text);
        if !is_function {
            return Ok(());
        }

        let scope = self
            .annotation_scope
            .clone()
            .or_else(|| self.scopes.last().map(|scope| scope.name.clone()))
            .unwrap_or_else(|| "Global".to_owned());
        let function_name = self.tokens[self.index + 1].text.as_str();
        let key = script_symbol_function_key(&scope, function_name)?;
        let kind = self.annotation_kind.unwrap_or_else(|| {
            if scope.eq_ignore_ascii_case("Global") {
                ScriptSymbolKind::GLOBAL_FUNCTION
            } else {
                ScriptSymbolKind::CLASS_FUNCTION
            }
        });
        let fingerprint = if self.annotation_kind.is_none() {
            create_definition_fingerprint(self.tokens, self.index)?
        } else {
            None
        };
        self.symbols.insert(key, kind, fingerprint);
        self.clear_annotation();
        Ok(())
    }

    fn results(
        &mut self,
    ) -> Result<Vec<WitcherScriptFunctionSymbol>, WitcherScriptSymbolReaderError> {
        let members = self.members.values.clone();
        for member in members.iter().filter(|member| member.is_default) {
            let field_key = script_symbol_key(&["Fields", &member.owner, &member.name])?;
            if let Some(field_type) = self
                .members
                .get(&field_key)
                .map(|field| field.type_name.clone())
            {
                let default_key = member.key()?;
                if let Some(index) = self
                    .members
                    .indices
                    .get(&default_key.to_uppercase())
                    .copied()
                {
                    self.members.values[index].type_name = field_type;
                }
            }
        }

        let mut symbols = self.symbols.values.clone();
        symbols.sort_by(|left, right| ordinal_ignore_case_cmp(&left.key, &right.key));
        let mut result = Vec::with_capacity(symbols.len() + self.members.values.len());
        for symbol in symbols {
            result.push(WitcherScriptFunctionSymbol {
                key: symbol.key,
                kind: symbol.kind,
                definition_fingerprint: if symbol.count == 1 {
                    symbol.fingerprint
                } else {
                    None
                },
                is_vanilla_equivalent: false,
                member: None,
            });
        }
        for member in &self.members.values {
            result.push(WitcherScriptFunctionSymbol {
                key: member.key()?,
                kind: member.kind(),
                definition_fingerprint: None,
                is_vanilla_equivalent: false,
                member: Some(member.clone()),
            });
        }
        Ok(result)
    }
}

fn join_tokens(tokens: &[LexToken], start: usize, end: usize) -> String {
    tokens[start..=end]
        .iter()
        .map(|token| token.text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

fn declaration_start(tokens: &[LexToken], mut position: usize) -> usize {
    while position > 0 && !matches!(tokens[position - 1].text.as_str(), "{" | "}" | ";") {
        position -= 1;
    }
    position
}

fn declaration_end(tokens: &[LexToken], mut position: usize) -> usize {
    let mut depth = 0_i32;
    while position < tokens.len() {
        let next = tokens[position].text.as_str();
        if depth == 0 && matches!(next, ";" | "}") {
            break;
        }
        if matches!(next, "{" | "(" | "[") {
            depth += 1;
        } else if matches!(next, "}" | ")" | "]") {
            depth -= 1;
        }
        position += 1;
    }
    position
}

fn defaults_block_end(tokens: &[LexToken], mut position: usize) -> usize {
    let mut depth = 1_i32;
    while position < tokens.len() && depth > 0 {
        match tokens[position].text.as_str() {
            "{" => depth += 1,
            "}" => depth -= 1,
            _ => {}
        }
        if depth > 0 {
            position += 1;
        }
    }
    position
}

fn is_function_annotation(value: &str) -> bool {
    ["wrapMethod", "replaceMethod", "addMethod"]
        .iter()
        .any(|candidate| value.eq_ignore_ascii_case(candidate))
}

fn annotation_kind(annotation: &str, scope: &str) -> ScriptSymbolKind {
    if annotation.eq_ignore_ascii_case("wrapMethod") {
        ScriptSymbolKind::WRAPPED_FUNCTION
    } else if annotation.eq_ignore_ascii_case("addMethod") {
        ScriptSymbolKind::ADDED_FUNCTION
    } else if scope.eq_ignore_ascii_case("Global") {
        ScriptSymbolKind::GLOBAL_REPLACEMENT
    } else {
        ScriptSymbolKind::CLASS_REPLACEMENT
    }
}

fn is_identifier(value: &str) -> bool {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    is_identifier_start(first) && chars.all(is_identifier_part)
}

fn is_identifier_start(value: char) -> bool {
    (value as u32) <= 0xFFFF && (value.is_alphabetic() || value == '_')
}

fn is_identifier_part(value: char) -> bool {
    (value as u32) <= 0xFFFF && (value.is_alphanumeric() || value == '_')
}

fn is_digit(value: char) -> bool {
    (value as u32) <= 0xFFFF && value.is_numeric()
}

fn tokenize(text: &str, for_merge: bool) -> Result<Vec<LexToken>, WitcherScriptSymbolReaderError> {
    if for_merge && text.contains('\0') {
        return Err(WitcherScriptSymbolReaderError::InvalidData(
            "NUL characters are not valid in merge-comparison source.".to_owned(),
        ));
    }

    let chars: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        let current = chars[index];
        if current.is_whitespace() {
            index += 1;
            continue;
        }
        if current == '/' && index + 1 < chars.len() && chars[index + 1] == '/' {
            index += 2;
            while index < chars.len() && chars[index] != '\r' && chars[index] != '\n' {
                index += 1;
            }
            continue;
        }
        if current == '/' && index + 1 < chars.len() && chars[index + 1] == '*' {
            index += 2;
            while index + 1 < chars.len() && (chars[index] != '*' || chars[index + 1] != '/') {
                index += 1;
            }
            if for_merge && index + 1 >= chars.len() {
                return Err(WitcherScriptSymbolReaderError::InvalidData(
                    "Unterminated block comment in merge-comparison source.".to_owned(),
                ));
            }
            index = chars.len().min(index + 2);
            continue;
        }
        if matches!(current, '"' | '\'') {
            let start = index;
            let quote = current;
            let mut closed = false;
            index += 1;
            while index < chars.len() {
                if chars[index] == '\\' && index + 1 < chars.len() {
                    index += 2;
                    continue;
                }
                let value = chars[index];
                index += 1;
                if value == quote {
                    closed = true;
                    break;
                }
            }
            if for_merge && !closed {
                return Err(WitcherScriptSymbolReaderError::InvalidData(
                    "Unterminated string literal in merge-comparison source.".to_owned(),
                ));
            }
            tokens.push(LexToken {
                text: chars[start..index].iter().collect(),
            });
            continue;
        }
        if is_identifier_start(current) {
            let start = index;
            index += 1;
            while index < chars.len() && is_identifier_part(chars[index]) {
                index += 1;
            }
            tokens.push(LexToken {
                text: chars[start..index].iter().collect(),
            });
            continue;
        }
        if is_digit(current)
            || (current == '.' && index + 1 < chars.len() && is_digit(chars[index + 1]))
        {
            let start = index;
            index += 1;
            let hexadecimal =
                current == '0' && index < chars.len() && matches!(chars[index], 'x' | 'X');
            while index < chars.len()
                && (is_identifier_part(chars[index])
                    || chars[index] == '.'
                    || (!hexadecimal
                        && matches!(chars[index], '+' | '-')
                        && matches!(chars[index - 1], 'e' | 'E')))
            {
                index += 1;
            }
            tokens.push(LexToken {
                text: chars[start..index].iter().collect(),
            });
            continue;
        }
        if for_merge {
            if let Some(operator) = MERGE_OPERATORS
                .iter()
                .copied()
                .find(|operator| starts_with_operator(&chars, index, operator))
            {
                tokens.push(LexToken {
                    text: operator.to_owned(),
                });
                index += operator.chars().count();
                continue;
            }
        }
        tokens.push(LexToken {
            text: current.to_string(),
        });
        index += 1;
    }
    Ok(tokens)
}

fn starts_with_operator(chars: &[char], start: usize, operator: &str) -> bool {
    let mut index = start;
    for expected in operator.chars() {
        if chars.get(index) != Some(&expected) {
            return false;
        }
        index += 1;
    }
    true
}

fn create_definition_fingerprint(
    tokens: &[LexToken],
    function_index: usize,
) -> Result<Option<String>, WitcherScriptSymbolReaderError> {
    let mut start = function_index;
    while start > 0 && !matches!(tokens[start - 1].text.as_str(), "{" | "}" | ";") {
        start -= 1;
    }

    let body_start = (function_index..tokens.len())
        .find(|index| matches!(tokens[*index].text.as_str(), "{" | ";"));
    let Some(body_start) = body_start else {
        return Ok(None);
    };
    let mut end = body_start;
    if tokens[body_start].text == "{" {
        let mut depth = 1_i32;
        end = body_start + 1;
        while end < tokens.len() {
            match tokens[end].text.as_str() {
                "{" => depth += 1,
                "}" => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
            end += 1;
        }
        if end >= tokens.len() {
            return Ok(None);
        }
    }

    let mut hash = Sha256::new();
    for token in &tokens[start..=end] {
        // .NET's strict UTF-8 encoder rejects a non-BMP character split into
        // an unpaired UTF-16 surrogate token. String literals retain the pair.
        if token
            .text
            .chars()
            .any(|character| character as u32 > 0xFFFF)
            && !token.text.starts_with('"')
            && !token.text.starts_with('\'')
        {
            return Err(WitcherScriptSymbolReaderError::InvalidEncoding(
                "A function token cannot be encoded as strict UTF-8.".to_owned(),
            ));
        }
        let bytes = token.text.as_bytes();
        let length = i32::try_from(bytes.len()).map_err(|_| {
            WitcherScriptSymbolReaderError::InvalidData(
                "A function token is too large to fingerprint.".to_owned(),
            )
        })?;
        hash.update(length.to_le_bytes());
        hash.update(bytes);
    }
    let digest = hash.finalize();
    Ok(Some(
        digest.iter().map(|byte| format!("{byte:02X}")).collect(),
    ))
}

fn ordinal_ignore_case_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    left.to_uppercase()
        .encode_utf16()
        .cmp(right.to_uppercase().encode_utf16())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static NEXT_TEST_DIRECTORY: AtomicU64 = AtomicU64::new(1);

    fn options() -> WitcherScriptSymbolReadOptions {
        WitcherScriptSymbolReadOptions {
            include_members: true,
            collect_declared_types: true,
            collect_type_parents: true,
        }
    }

    fn read_text(source: &str) -> WitcherScriptSymbolReadResult {
        WitcherScriptSymbolReader::read_text(source, "sample.ws", options()).unwrap()
    }

    fn temp_dir() -> std::path::PathBuf {
        let sequence = NEXT_TEST_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "smr-witcher-symbol-reader-{}-{timestamp}-{sequence}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn function_symbol<'a>(
        symbols: &'a [WitcherScriptFunctionSymbol],
        key: &str,
    ) -> &'a WitcherScriptFunctionSymbol {
        symbols
            .iter()
            .find(|symbol| symbol.key.eq_ignore_ascii_case(key))
            .unwrap()
    }

    #[test]
    fn decodes_utf8_without_bom_and_with_utf8_bom() {
        assert_eq!(decode(b"class A {}").unwrap(), "class A {}");
        assert_eq!(decode(b"\xEF\xBB\xBFclass A {}").unwrap(), "class A {}");
    }

    #[test]
    fn decodes_strict_utf16_little_and_big_endian_bom_files() {
        let text = "class A {}";
        let mut little = vec![0xFF, 0xFE];
        for unit in text.encode_utf16() {
            little.extend_from_slice(&unit.to_le_bytes());
        }
        let mut big = vec![0xFE, 0xFF];
        for unit in text.encode_utf16() {
            big.extend_from_slice(&unit.to_be_bytes());
        }
        assert_eq!(decode(&little).unwrap(), text);
        assert_eq!(decode(&big).unwrap(), text);
    }

    #[test]
    fn rejects_invalid_utf8_and_invalid_utf16() {
        assert!(decode(&[0xFF, 0xFE, 0x00]).is_err());
        assert!(decode(&[0xFF, 0xFE, 0x00, 0xD8]).is_err());
        assert!(decode(&[0xFF]).is_err());
    }

    #[test]
    fn collects_declared_class_struct_and_enum_types_case_insensitively() {
        let result = read_text("class Actor {} struct Vector {} enum EState {} class actor {}");
        assert_eq!(result.declared_types, vec!["Actor", "Vector", "EState"]);
    }

    #[test]
    fn reads_global_and_class_functions_with_scope_and_fingerprints() {
        let result = read_text(
            "function GlobalCall() { return 1; } class Actor { function TakeDamage() { return 2; } }",
        );
        let global = function_symbol(&result.symbols, "Functions\\Global\\GlobalCall");
        let class = function_symbol(&result.symbols, "Functions\\Actor\\TakeDamage");
        assert_eq!(global.kind, ScriptSymbolKind::GLOBAL_FUNCTION);
        assert_eq!(class.kind, ScriptSymbolKind::CLASS_FUNCTION);
        assert!(global.definition_fingerprint.is_some());
        assert!(class.definition_fingerprint.is_some());
    }

    #[test]
    fn recognizes_events_as_function_symbols() {
        let result = read_text("class Actor { event OnSpawn() { } }");
        assert_eq!(
            function_symbol(&result.symbols, "Functions\\Actor\\OnSpawn").kind,
            ScriptSymbolKind::CLASS_FUNCTION
        );
    }

    #[test]
    fn detects_class_inheritance_and_declared_types() {
        let result = read_text("class Actor extends Entity { }");
        assert_eq!(
            result.type_parents,
            vec![("Actor".to_owned(), "Entity".to_owned())]
        );
    }

    #[test]
    fn state_functions_use_the_class_state_scope() {
        let result = read_text("state Idle in Actor { function OnEnter() { } }");
        assert!(result
            .symbols
            .iter()
            .any(|symbol| { symbol.key == "Functions\\ActorStateIdle\\OnEnter" }));
    }

    #[test]
    fn extracts_class_fields_and_defaults_through_the_compiler_parser() {
        let result = read_text(
            "class Actor { var health : int; default health = 100; function GetHealth() { return health; } }",
        );
        let field = result
            .symbols
            .iter()
            .find(|symbol| symbol.key == "Fields\\Actor\\health")
            .and_then(|symbol| symbol.member.as_ref())
            .unwrap();
        let default = result
            .symbols
            .iter()
            .find(|symbol| symbol.key == "Defaults\\Actor\\health")
            .and_then(|symbol| symbol.member.as_ref())
            .unwrap();
        assert_eq!(field.type_name, "int");
        assert_eq!(default.type_name, "int");
        assert_eq!(default.value, "100");
    }

    #[test]
    fn include_members_false_keeps_function_discovery_but_skips_fields() {
        let result = WitcherScriptSymbolReader::read_text(
            "class Actor { var health : int; function GetHealth() { } }",
            "sample.ws",
            WitcherScriptSymbolReadOptions {
                include_members: false,
                collect_declared_types: false,
                collect_type_parents: false,
            },
        )
        .unwrap();
        assert!(result
            .symbols
            .iter()
            .any(|symbol| symbol.key.ends_with("GetHealth")));
        assert!(!result.symbols.iter().any(|symbol| symbol.member.is_some()));
    }

    #[test]
    fn recognizes_add_wrap_and_replace_method_annotations() {
        let result = read_text(
            "@wrapMethod(Actor) function Wrapped() { } @replaceMethod(Actor) function Replaced() { } @addMethod(Actor) function Added() { }",
        );
        assert_eq!(
            function_symbol(&result.symbols, "Functions\\Actor\\Wrapped").kind,
            ScriptSymbolKind::WRAPPED_FUNCTION
        );
        assert_eq!(
            function_symbol(&result.symbols, "Functions\\Actor\\Replaced").kind,
            ScriptSymbolKind::CLASS_REPLACEMENT
        );
        assert_eq!(
            function_symbol(&result.symbols, "Functions\\Actor\\Added").kind,
            ScriptSymbolKind::ADDED_FUNCTION
        );
        assert!(result
            .symbols
            .iter()
            .filter(|symbol| symbol.kind.contains_any(
                ScriptSymbolKind::WRAPPED_FUNCTION
                    | ScriptSymbolKind::CLASS_REPLACEMENT
                    | ScriptSymbolKind::ADDED_FUNCTION
            ))
            .all(|symbol| symbol.definition_fingerprint.is_none()));
    }

    #[test]
    fn recognizes_global_replace_method_annotation_without_a_scope() {
        let result = read_text("@replaceMethod function GlobalReplacement() { }");
        assert_eq!(
            function_symbol(&result.symbols, "Functions\\Global\\GlobalReplacement").kind,
            ScriptSymbolKind::GLOBAL_REPLACEMENT
        );
    }

    #[test]
    fn extracts_add_field_annotation_into_an_annotated_member() {
        let result = read_text("@addField(Actor) var extra : int;");
        let member = result
            .symbols
            .iter()
            .find(|symbol| symbol.key == "Fields\\Actor\\extra")
            .and_then(|symbol| symbol.member.as_ref())
            .unwrap();
        assert!(member.is_annotation);
        assert_eq!(member.type_name, "int");
    }

    #[test]
    fn duplicate_function_definitions_combine_kinds_and_drop_fingerprints() {
        let result =
            read_text("class Actor { function Run() { } } @wrapMethod(Actor) function Run() { }");
        let symbol = function_symbol(&result.symbols, "Functions\\Actor\\Run");
        assert!(symbol.kind.contains_any(ScriptSymbolKind::CLASS_FUNCTION));
        assert!(symbol.kind.contains_any(ScriptSymbolKind::WRAPPED_FUNCTION));
        assert!(symbol.definition_fingerprint.is_none());
    }

    #[test]
    fn field_parser_failures_are_reported_with_the_source_filename() {
        let result = WitcherScriptSymbolReader::read_text(
            "class Actor { var broken : ; }",
            "actors.ws",
            options(),
        )
        .unwrap();
        assert_eq!(result.member_warnings.len(), 1);
        assert!(result.member_warnings[0].starts_with("actors.ws:"));
    }

    #[test]
    fn malformed_add_field_annotation_is_consumed_without_a_member_warning() {
        let result = WitcherScriptSymbolReader::read_text(
            "@addField(Actor) var broken : ;",
            "actors.ws",
            options(),
        )
        .unwrap();
        assert!(result.member_warnings.is_empty());
        assert!(result.symbols.is_empty());
    }

    #[test]
    fn fingerprints_ignore_whitespace_and_comments_but_include_the_body() {
        let first = read_text("class Actor { public function Run() { return 1; } }");
        let second = read_text("class Actor { public function Run(){ /* comment */ return 1 ; } }");
        let changed = read_text("class Actor { public function Run() { return 2; } }");
        let key = "Functions\\Actor\\Run";
        assert_eq!(
            function_symbol(&first.symbols, key).definition_fingerprint,
            function_symbol(&second.symbols, key).definition_fingerprint
        );
        assert_ne!(
            function_symbol(&first.symbols, key).definition_fingerprint,
            function_symbol(&changed.symbols, key).definition_fingerprint
        );
    }

    #[test]
    fn fingerprint_includes_modifiers_before_the_function_keyword() {
        let first = read_text("class Actor { public function Run() { } }");
        let second = read_text("class Actor { private function Run() { } }");
        assert_ne!(
            function_symbol(&first.symbols, "Functions\\Actor\\Run").definition_fingerprint,
            function_symbol(&second.symbols, "Functions\\Actor\\Run").definition_fingerprint
        );
    }

    #[test]
    fn duplicate_function_declarations_are_not_fingerprintable() {
        let result = read_text("function Run() { } function Run() { }");
        assert!(function_symbol(&result.symbols, "Functions\\Global\\Run")
            .definition_fingerprint
            .is_none());
    }

    #[test]
    fn marks_matching_ordinary_function_definitions_as_vanilla_equivalent() {
        let vanilla = read_text("class Actor { function Run() { return 1; } }");
        let modified = read_text("class Actor { function Run() { return 1; } }");
        let marked =
            WitcherScriptSymbolReader::mark_vanilla_equivalent(&modified.symbols, &vanilla.symbols)
                .unwrap();
        assert!(function_symbol(&marked, "Functions\\Actor\\Run").is_vanilla_equivalent);
    }

    #[test]
    fn changed_function_bodies_are_not_vanilla_equivalent() {
        let vanilla = read_text("function Run() { return 1; }");
        let modified = read_text("function Run() { return 2; }");
        let marked =
            WitcherScriptSymbolReader::mark_vanilla_equivalent(&modified.symbols, &vanilla.symbols)
                .unwrap();
        assert!(!function_symbol(&marked, "Functions\\Global\\Run").is_vanilla_equivalent);
    }

    #[test]
    fn matching_scoped_members_compare_using_the_other_sides_inherited_type() {
        let member = ScopedScriptMember {
            owner: "Actor".to_owned(),
            name: "Health".to_owned(),
            type_name: String::new(),
            flags: 0,
            binding: String::new(),
            value: "100".to_owned(),
            is_default: true,
            is_annotation: false,
        };
        let vanilla_member = ScopedScriptMember {
            type_name: "int".to_owned(),
            ..member.clone()
        };
        let mod_symbols = vec![WitcherScriptFunctionSymbol {
            key: member.key().unwrap(),
            kind: member.kind(),
            definition_fingerprint: None,
            is_vanilla_equivalent: false,
            member: Some(member),
        }];
        let vanilla_symbols = vec![WitcherScriptFunctionSymbol {
            key: vanilla_member.key().unwrap(),
            kind: vanilla_member.kind(),
            definition_fingerprint: None,
            is_vanilla_equivalent: false,
            member: Some(vanilla_member),
        }];
        let marked =
            WitcherScriptSymbolReader::mark_vanilla_equivalent(&mod_symbols, &vanilla_symbols)
                .unwrap();
        assert!(marked[0].is_vanilla_equivalent);
    }

    #[test]
    fn annotated_members_are_never_marked_vanilla_equivalent() {
        let member = ScopedScriptMember {
            owner: "Actor".to_owned(),
            name: "Health".to_owned(),
            type_name: "int".to_owned(),
            flags: 0,
            binding: String::new(),
            value: String::new(),
            is_default: false,
            is_annotation: true,
        };
        let symbol = WitcherScriptFunctionSymbol {
            key: member.key().unwrap(),
            kind: member.kind(),
            definition_fingerprint: None,
            is_vanilla_equivalent: false,
            member: Some(member),
        };
        let marked = WitcherScriptSymbolReader::mark_vanilla_equivalent(
            std::slice::from_ref(&symbol),
            std::slice::from_ref(&symbol),
        )
        .unwrap();
        assert!(!marked[0].is_vanilla_equivalent);
    }

    #[test]
    fn duplicate_vanilla_symbol_keys_are_rejected() {
        let symbol = WitcherScriptFunctionSymbol {
            key: "Functions\\Global\\Run".to_owned(),
            kind: ScriptSymbolKind::GLOBAL_FUNCTION,
            definition_fingerprint: Some("AA".to_owned()),
            is_vanilla_equivalent: false,
            member: None,
        };
        let duplicate_key = WitcherScriptFunctionSymbol {
            key: symbol.key.to_lowercase(),
            ..symbol.clone()
        };
        assert!(WitcherScriptSymbolReader::mark_vanilla_equivalent(
            std::slice::from_ref(&symbol),
            &[symbol.clone(), duplicate_key],
        )
        .is_err());
    }

    #[test]
    fn have_equivalent_code_ignores_whitespace_comments_and_groups_compound_operators() {
        let root = temp_dir();
        let first = root.join("first.ws");
        let second = root.join("second.ws");
        fs::write(&first, "a >>>= b; // comment\n").unwrap();
        fs::write(&second, "a>>>=b;").unwrap();
        assert!(WitcherScriptSymbolReader::have_equivalent_code(
            &first, &second
        ));
    }

    #[test]
    fn have_equivalent_code_returns_false_for_unterminated_comments_strings_and_nul() {
        let root = temp_dir();
        let first = root.join("first.ws");
        let second = root.join("second.ws");
        fs::write(&first, "a /* unterminated").unwrap();
        fs::write(&second, "a /* unterminated").unwrap();
        assert!(!WitcherScriptSymbolReader::have_equivalent_code(
            &first, &second
        ));
        fs::write(&first, "a = \"unterminated").unwrap();
        fs::write(&second, "a = \"unterminated").unwrap();
        assert!(!WitcherScriptSymbolReader::have_equivalent_code(
            &first, &second
        ));
        fs::write(&first, b"a\0b").unwrap();
        fs::write(&second, b"a\0b").unwrap();
        assert!(!WitcherScriptSymbolReader::have_equivalent_code(
            &first, &second
        ));
    }

    #[test]
    fn normal_symbol_scan_tolerates_unterminated_comments_and_strings() {
        let result = read_text("function Run() { var text = \"unterminated; /* comment");
        assert!(result
            .symbols
            .iter()
            .any(|symbol| symbol.key.ends_with("Run")));
    }

    #[test]
    fn rejects_whitespace_only_paths() {
        assert!(
            WitcherScriptSymbolReader::read("   ", WitcherScriptSymbolReadOptions::default())
                .is_err()
        );
    }
}
