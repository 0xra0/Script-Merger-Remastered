//! Strict XML-resource parsing for the XML override analyzer.
//!
//! This ports the `ReadXml`, `GetContext`, `GetMountedDlcName`, parameter
//! canonicalization and equipment-rule projection from
//! `FileIndex/XmlOverrideConflictAnalyzer.cs`. Bundle extraction remains the
//! responsibility of the bundle reader; this module consumes decoded resource
//! bytes and preserves the resource metadata used by the analyzer.

use crate::bundle_file::{read_resources as read_bundle_resources, BundleFileError};
use crate::xml_equipment_variant_analysis::{
    XmlEquipmentRule, XmlEquipmentVariants, XmlOverrideDefinition, XmlOverrideDefinitionKey,
    XmlOverrideSource, XmlParameterMap,
};
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use std::collections::HashSet;
use std::error::Error;
use std::fmt;
use std::path::Path;

const MAX_XML_CHARACTERS: usize = 64 * 1024 * 1024;
const SUPPORTED_DEFINITION_TYPES: [&str; 9] = [
    "attitude",
    "ability",
    "item",
    "item_extension",
    "set",
    "usable_item",
    "res",
    "reward",
    "card",
];
const IDENTITY_ATTRIBUTES: [&str; 3] = ["name", "id", "index"];

/// One XML resource already extracted from a bundle or loose file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlOverrideResource {
    pub path: String,
    pub content: Vec<u8>,
}

impl XmlOverrideResource {
    pub fn new(path: impl Into<String>, content: impl Into<Vec<u8>>) -> Self {
        Self {
            path: path.into(),
            content: content.into(),
        }
    }
}

/// A parsing failure with a resource-relative location when available.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum XmlOverrideReadError {
    InvalidEncoding(String),
    UnsupportedEncoding(String),
    DocumentTooLarge {
        characters: usize,
        maximum: usize,
    },
    DtdProhibited,
    InvalidXml {
        message: String,
        line: usize,
        column: usize,
    },
    DuplicateAttribute(String),
    MultipleRoots,
    UnclosedElement,
    MissingRoot,
}

impl fmt::Display for XmlOverrideReadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidEncoding(message) => write!(formatter, "invalid XML encoding: {message}"),
            Self::UnsupportedEncoding(name) => {
                write!(formatter, "unsupported XML encoding: {name}")
            }
            Self::DocumentTooLarge {
                characters,
                maximum,
            } => write!(
                formatter,
                "XML document contains {characters} characters; maximum is {maximum}"
            ),
            Self::DtdProhibited => write!(formatter, "DTD processing is prohibited"),
            Self::InvalidXml {
                message,
                line,
                column,
            } => write!(
                formatter,
                "invalid XML at line {line}, column {column}: {message}"
            ),
            Self::DuplicateAttribute(name) => {
                write!(formatter, "duplicate XML attribute: {name}")
            }
            Self::MultipleRoots => write!(formatter, "XML document contains multiple roots"),
            Self::UnclosedElement => write!(formatter, "XML document contains an unclosed element"),
            Self::MissingRoot => write!(formatter, "XML document has no root element"),
        }
    }
}

impl Error for XmlOverrideReadError {}

impl From<XmlOverrideReadError> for String {
    fn from(error: XmlOverrideReadError) -> String {
        error.to_string()
    }
}

/// A resource parse issue paired with the source metadata that produced it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlOverrideReadIssue {
    pub source: XmlOverrideSource,
    pub error: XmlOverrideReadError,
}

/// Aggregate result for a best-effort read of several already-extracted XML
/// resources. Successfully parsed definitions are retained when another
/// resource is malformed, matching the callback-based C# `ReadResources` path.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct XmlOverrideReadBatch {
    pub definitions: Vec<XmlOverrideDefinition>,
    pub issues: Vec<XmlOverrideReadIssue>,
}

/// Return the first mounted DLC segment from a resource path beginning with
/// `dlc`, using ordinal-ignore-case matching and either slash convention.
pub fn get_mounted_dlc_name(resource_path: &str) -> Option<String> {
    let normalized = resource_path.replace('/', "\\");
    let mut segments = normalized
        .split('\\')
        .map(str::trim)
        .filter(|segment| !segment.is_empty());
    let first = segments.next()?;
    if !ordinal_ignore_case_eq(first, "dlc") {
        return None;
    }
    segments.next().map(str::to_owned)
}

/// Derive the game's Normal/New Game+ context from the resource path.
pub fn get_xml_context(resource_path: &str) -> String {
    let path = resource_path.replace('/', "\\");
    if path
        .split('\\')
        .any(|segment| segment.to_ascii_lowercase().ends_with("_plus"))
    {
        "New Game+".to_owned()
    } else {
        "Normal".to_owned()
    }
}

/// Parse one XML resource into the supported definition records.
///
/// The parser prohibits DTDs, limits the decoded document to 64 Mi characters,
/// supports UTF-8 and BOM-marked UTF-16, accepts the game's `UTF8-BOM` alias,
/// and tolerates repeated `stackable` attributes only on the exact
/// `redxml/definitions/items/item` path, retaining the first value.
pub fn read_xml(
    content: &[u8],
    source: &XmlOverrideSource,
) -> Result<Vec<XmlOverrideDefinition>, XmlOverrideReadError> {
    let decoded = decode_xml(content)?;
    let character_count = decoded.encode_utf16().count();
    if character_count > MAX_XML_CHARACTERS {
        return Err(XmlOverrideReadError::DocumentTooLarge {
            characters: character_count,
            maximum: MAX_XML_CHARACTERS,
        });
    }

    // `GameXmlReader.Load`: the repeated-`stackable` recovery applies to the
    // parse the same way it does for the analyzer.
    let root = crate::game_xml_reader::load(content, MAX_XML_CHARACTERS as u64, parse_document)?;
    let Some(definitions) = root
        .elements()
        .find(|element| ordinal_ignore_case_eq(element.local_name(), "definitions"))
    else {
        return Ok(Vec::new());
    };

    let context = get_xml_context(&source.resource_path);
    let mut result = Vec::new();
    for container in definitions.elements() {
        for definition in container.elements() {
            let definition_type = definition.local_name();
            if !SUPPORTED_DEFINITION_TYPES
                .iter()
                .any(|supported| ordinal_ignore_case_eq(definition_type, supported))
            {
                continue;
            }

            // The C# reader prioritizes name, then id, then index regardless
            // of the order in which those attributes appear in the XML.
            let identity_attribute = IDENTITY_ATTRIBUTES
                .iter()
                .find_map(|name| definition.find_attribute(name));
            let Some(identity_attribute) = identity_attribute else {
                continue;
            };
            let identity = normalize_identity(&identity_attribute.value);
            if identity.is_empty() {
                continue;
            }

            let conflict_mode = definition
                .find_attribute("on_conflict")
                .map(|attribute| normalize_value(&attribute.value).to_lowercase())
                .unwrap_or_default();
            let parameters = read_parameters(definition, &identity_attribute.local_name);
            let equipment_variants = read_equipment_variants(definition);
            result.push(XmlOverrideDefinition {
                key: XmlOverrideDefinitionKey {
                    context: context.clone(),
                    container: container.local_name().to_lowercase(),
                    definition_type: definition_type.to_lowercase(),
                    identity,
                },
                conflict_mode,
                parameters,
                source: source.clone(),
                equipment_variants,
                declaration_order: Some(result.len() as i32),
            });
        }
    }

    Ok(result)
}

/// A strict bundle read can fail either while decoding the POTATO70 resource
/// or while parsing the first selected XML document.
#[derive(Debug)]
pub enum XmlOverrideBundleReadError {
    Bundle(BundleFileError),
    Xml(XmlOverrideReadIssue),
}

impl fmt::Display for XmlOverrideBundleReadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bundle(error) => write!(formatter, "{error}"),
            Self::Xml(issue) => {
                write!(formatter, "{}: {}", issue.source.resource_path, issue.error)
            }
        }
    }
}

impl Error for XmlOverrideBundleReadError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Bundle(error) => Some(error),
            Self::Xml(issue) => Some(&issue.error),
        }
    }
}

/// Strict counterpart of `XmlOverrideConflictAnalyzer.ReadBundle`.
///
/// Only `.xml` resource paths are requested; duplicates are removed using
/// ordinal-ignore-case comparison while preserving the first requested name.
/// Returned definitions follow the bundle's index order, as in C#.
pub fn read_bundle<I, S>(
    bundle_path: impl AsRef<Path>,
    resource_paths: I,
    source_template: &XmlOverrideSource,
) -> Result<Vec<XmlOverrideDefinition>, XmlOverrideBundleReadError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let xml_paths = select_xml_resource_paths(resource_paths);
    if xml_paths.is_empty() {
        return Ok(Vec::new());
    }
    let resources = read_bundle_resources(bundle_path, xml_paths.iter())
        .map_err(XmlOverrideBundleReadError::Bundle)?
        .into_iter()
        .map(|resource| XmlOverrideResource::new(resource.path, resource.content));
    read_resources_strict(resources, source_template).map_err(XmlOverrideBundleReadError::Xml)
}

/// Callback-style counterpart of `XmlOverrideConflictAnalyzer.ReadBundle`.
/// A malformed XML resource is retained as an issue while other resources
/// continue to be parsed; bundle/index/decompression errors still fail the read.
pub fn read_bundle_best_effort<I, S>(
    bundle_path: impl AsRef<Path>,
    resource_paths: I,
    source_template: &XmlOverrideSource,
) -> Result<XmlOverrideReadBatch, BundleFileError>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let xml_paths = select_xml_resource_paths(resource_paths);
    if xml_paths.is_empty() {
        return Ok(XmlOverrideReadBatch::default());
    }
    let resources = read_bundle_resources(bundle_path, xml_paths.iter())?
        .into_iter()
        .map(|resource| XmlOverrideResource::new(resource.path, resource.content));
    Ok(read_resources(resources, source_template))
}

fn select_xml_resource_paths<I, S>(resource_paths: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut selected = Vec::new();
    let mut seen = HashSet::new();
    for resource_path in resource_paths {
        let resource_path = resource_path.as_ref();
        if !resource_path.to_ascii_lowercase().ends_with(".xml") {
            continue;
        }
        if seen.insert(ordinal_ignore_case_key(resource_path)) {
            selected.push(resource_path.to_owned());
        }
    }
    selected
}

/// Best-effort parsing of XML resources. Non-XML paths and duplicate resource
/// paths (ordinal-ignore-case) are ignored. A bad resource is recorded while
/// other resources continue to be processed.
pub fn read_resources(
    resources: impl IntoIterator<Item = XmlOverrideResource>,
    source_template: &XmlOverrideSource,
) -> XmlOverrideReadBatch {
    let mut batch = XmlOverrideReadBatch::default();
    let mut seen = HashSet::new();
    for resource in resources {
        if !resource.path.to_lowercase().ends_with(".xml") {
            continue;
        }
        let key = ordinal_ignore_case_key(&resource.path);
        if !seen.insert(key) {
            continue;
        }
        let mut source = source_template.clone();
        source.resource_path = resource.path;
        if let Some(dlc_name) = get_mounted_dlc_name(&source.resource_path) {
            source.dlc_name = dlc_name;
        }
        match read_xml(&resource.content, &source) {
            Ok(mut definitions) => batch.definitions.append(&mut definitions),
            Err(error) => batch.issues.push(XmlOverrideReadIssue { source, error }),
        }
    }
    batch
}

/// Strict variant of [`read_resources`]: stop at the first malformed XML
/// resource rather than collecting an issue and continuing.
pub fn read_resources_strict(
    resources: impl IntoIterator<Item = XmlOverrideResource>,
    source_template: &XmlOverrideSource,
) -> Result<Vec<XmlOverrideDefinition>, XmlOverrideReadIssue> {
    let mut definitions = Vec::new();
    let mut seen = HashSet::new();
    for resource in resources {
        if !resource.path.to_lowercase().ends_with(".xml") {
            continue;
        }
        if !seen.insert(ordinal_ignore_case_key(&resource.path)) {
            continue;
        }
        let mut source = source_template.clone();
        source.resource_path = resource.path;
        if let Some(dlc_name) = get_mounted_dlc_name(&source.resource_path) {
            source.dlc_name = dlc_name;
        }
        match read_xml(&resource.content, &source) {
            Ok(mut values) => definitions.append(&mut values),
            Err(error) => return Err(XmlOverrideReadIssue { source, error }),
        }
    }
    Ok(definitions)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct XmlAttribute {
    qualified_name: String,
    local_name: String,
    value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum XmlContent {
    Text(String),
    Element(XmlNode),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct XmlNode {
    qualified_name: String,
    attributes: Vec<XmlAttribute>,
    content: Vec<XmlContent>,
}

impl XmlNode {
    fn local_name(&self) -> &str {
        self.qualified_name
            .rsplit(':')
            .next()
            .unwrap_or(&self.qualified_name)
    }

    fn elements(&self) -> impl Iterator<Item = &XmlNode> {
        self.content.iter().filter_map(|part| match part {
            XmlContent::Element(element) => Some(element),
            XmlContent::Text(_) => None,
        })
    }

    fn has_elements(&self) -> bool {
        self.content
            .iter()
            .any(|part| matches!(part, XmlContent::Element(_)))
    }

    fn value(&self) -> String {
        let mut value = String::new();
        for part in &self.content {
            match part {
                XmlContent::Text(text) => value.push_str(text),
                XmlContent::Element(element) => value.push_str(&element.value()),
            }
        }
        value
    }

    fn find_attribute(&self, local_name: &str) -> Option<&XmlAttribute> {
        self.attributes
            .iter()
            .find(|attribute| ordinal_ignore_case_eq(&attribute.local_name, local_name))
    }

    fn descendants_and_self(&self) -> impl Iterator<Item = &XmlNode> {
        let mut nodes = Vec::new();
        collect_descendants(self, &mut nodes);
        nodes.into_iter()
    }
}

fn collect_descendants<'a>(node: &'a XmlNode, result: &mut Vec<&'a XmlNode>) {
    result.push(node);
    for child in node.elements() {
        collect_descendants(child, result);
    }
}

pub fn decode_xml(bytes: &[u8]) -> Result<String, XmlOverrideReadError> {
    let (text, encoding, had_bom) = if bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
        (
            std::str::from_utf8(&bytes[3..])
                .map_err(|error| XmlOverrideReadError::InvalidEncoding(error.to_string()))?
                .to_owned(),
            "utf-8",
            true,
        )
    } else if bytes.starts_with(&[0xff, 0xfe]) {
        (decode_utf16(&bytes[2..], true)?, "utf-16le", true)
    } else if bytes.starts_with(&[0xfe, 0xff]) {
        (decode_utf16(&bytes[2..], false)?, "utf-16be", true)
    } else if bytes.starts_with(&[0x3c, 0x00, 0x3f, 0x00]) {
        (decode_utf16(bytes, true)?, "utf-16le", false)
    } else if bytes.starts_with(&[0x00, 0x3c, 0x00, 0x3f]) {
        (decode_utf16(bytes, false)?, "utf-16be", false)
    } else {
        (
            std::str::from_utf8(bytes)
                .map_err(|error| XmlOverrideReadError::InvalidEncoding(error.to_string()))?
                .to_owned(),
            "utf-8",
            false,
        )
    };

    if let Some(declared) = declared_encoding(&text) {
        let normalized = declared.to_ascii_lowercase();
        let accepted = match normalized.as_str() {
            "utf-8" | "utf8" => encoding == "utf-8",
            "utf8-bom" => encoding == "utf-8" && had_bom,
            "utf-16" => encoding == "utf-16le" || encoding == "utf-16be",
            "utf-16le" => encoding == "utf-16le",
            "utf-16be" => encoding == "utf-16be",
            _ => false,
        };
        if !accepted {
            return Err(XmlOverrideReadError::UnsupportedEncoding(declared));
        }
    }
    Ok(text)
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> Result<String, XmlOverrideReadError> {
    if !bytes.len().is_multiple_of(2) {
        return Err(XmlOverrideReadError::InvalidEncoding(
            "UTF-16 input has an odd byte count".to_owned(),
        ));
    }
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            if little_endian {
                u16::from_le_bytes([pair[0], pair[1]])
            } else {
                u16::from_be_bytes([pair[0], pair[1]])
            }
        })
        .collect();
    String::from_utf16(&units)
        .map_err(|error| XmlOverrideReadError::InvalidEncoding(error.to_string()))
}

fn declared_encoding(text: &str) -> Option<String> {
    let declaration = text.trim_start_matches('\u{feff}').trim_start();
    let declaration = declaration.strip_prefix("<?xml")?;
    let end = declaration.find("?>")?;
    let body = &declaration[..end];
    let lower = body.to_ascii_lowercase();
    let index = lower.find("encoding")? + "encoding".len();
    let after = body[index..].trim_start();
    let after = after.strip_prefix('=')?.trim_start();
    let quote = after.chars().next()?;
    if quote != '\'' && quote != '"' {
        return None;
    }
    let value = &after[quote.len_utf8()..];
    let close = value.find(quote)?;
    Some(value[..close].to_owned())
}

fn parse_document(text: &str) -> Result<XmlNode, XmlOverrideReadError> {
    let mut reader = Reader::from_str(text);
    reader.config_mut().trim_text(false);
    let mut stack: Vec<XmlNode> = Vec::new();
    let mut raw_path: Vec<String> = Vec::new();
    let mut root: Option<XmlNode> = None;

    loop {
        match reader.read_event() {
            Ok(Event::Start(event)) => {
                let node = start_node(&event, &raw_path)?;
                raw_path.push(node.qualified_name.clone());
                stack.push(node);
            }
            Ok(Event::Empty(event)) => {
                let node = start_node(&event, &raw_path)?;
                attach_node(&mut stack, &mut root, node)?;
            }
            Ok(Event::Text(event)) => {
                let value = event
                    .xml_content(quick_xml::XmlVersion::Implicit1_0)
                    .map_err(|error| {
                        parse_error(text, reader.buffer_position() as usize, error.to_string())
                    })?;
                if let Some(parent) = stack.last_mut() {
                    parent.content.push(XmlContent::Text(value.into_owned()));
                } else if !value.trim().is_empty() {
                    return Err(parse_error(
                        text,
                        reader.buffer_position() as usize,
                        "text appears outside the document element".to_owned(),
                    ));
                }
            }
            Ok(Event::CData(event)) => {
                let value = event
                    .xml_content(quick_xml::XmlVersion::Implicit1_0)
                    .map_err(|error| {
                        parse_error(text, reader.buffer_position() as usize, error.to_string())
                    })?;
                if let Some(parent) = stack.last_mut() {
                    parent.content.push(XmlContent::Text(value.into_owned()));
                } else {
                    return Err(parse_error(
                        text,
                        reader.buffer_position() as usize,
                        "CDATA appears outside the document element".to_owned(),
                    ));
                }
            }
            Ok(Event::GeneralRef(event)) => {
                let name = event.decode().map_err(|error| {
                    parse_error(text, reader.buffer_position() as usize, error.to_string())
                })?;
                let reference = format!("&{name};");
                let value = quick_xml::escape::unescape(&reference).map_err(|error| {
                    parse_error(text, reader.buffer_position() as usize, error.to_string())
                })?;
                if let Some(parent) = stack.last_mut() {
                    parent.content.push(XmlContent::Text(value.into_owned()));
                } else {
                    return Err(parse_error(
                        text,
                        reader.buffer_position() as usize,
                        "entity reference appears outside the document element".to_owned(),
                    ));
                }
            }
            Ok(Event::End(event)) => {
                let node = stack.pop().ok_or_else(|| {
                    parse_error(
                        text,
                        reader.buffer_position() as usize,
                        "unexpected closing element".to_owned(),
                    )
                })?;
                raw_path.pop();
                let closing = String::from_utf8_lossy(event.name().as_ref()).into_owned();
                if node.qualified_name != closing {
                    return Err(parse_error(
                        text,
                        reader.buffer_position() as usize,
                        format!(
                            "closing element {closing} does not match {}",
                            node.qualified_name
                        ),
                    ));
                }
                attach_node(&mut stack, &mut root, node)?;
            }
            Ok(Event::DocType(_)) => return Err(XmlOverrideReadError::DtdProhibited),
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(error) => {
                return Err(parse_error(
                    text,
                    reader.buffer_position() as usize,
                    error.to_string(),
                ));
            }
        }
    }

    if !stack.is_empty() {
        return Err(XmlOverrideReadError::UnclosedElement);
    }
    root.ok_or(XmlOverrideReadError::MissingRoot)
}

fn start_node(
    event: &BytesStart<'_>,
    parent_path: &[String],
) -> Result<XmlNode, XmlOverrideReadError> {
    let qualified_name = String::from_utf8_lossy(event.name().as_ref()).into_owned();
    let game_item = qualified_name == "item"
        && parent_path.len() == 3
        && parent_path[0] == "redxml"
        && parent_path[1] == "definitions"
        && parent_path[2] == "items";
    let mut attributes = Vec::new();
    let mut seen = HashSet::new();
    let mut seen_stackable = false;

    for attribute in event.attributes().with_checks(false) {
        let attribute = attribute.map_err(|error| XmlOverrideReadError::InvalidXml {
            message: error.to_string(),
            line: 1,
            column: 1,
        })?;
        let raw_name = String::from_utf8_lossy(attribute.key.as_ref()).into_owned();
        let value = attribute
            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .map_err(|error| XmlOverrideReadError::InvalidXml {
                message: error.to_string(),
                line: 1,
                column: 1,
            })?
            .into_owned();

        if !seen.insert(raw_name.clone()) {
            if game_item && raw_name == "stackable" && seen_stackable {
                continue;
            }
            return Err(XmlOverrideReadError::DuplicateAttribute(raw_name));
        }
        if game_item && raw_name == "stackable" {
            seen_stackable = true;
        }
        attributes.push(XmlAttribute {
            local_name: raw_name.rsplit(':').next().unwrap_or(&raw_name).to_owned(),
            qualified_name: raw_name,
            value,
        });
    }

    Ok(XmlNode {
        qualified_name,
        attributes,
        content: Vec::new(),
    })
}

fn attach_node(
    stack: &mut [XmlNode],
    root: &mut Option<XmlNode>,
    node: XmlNode,
) -> Result<(), XmlOverrideReadError> {
    if let Some(parent) = stack.last_mut() {
        parent.content.push(XmlContent::Element(node));
    } else if root.is_none() {
        *root = Some(node);
    } else {
        return Err(XmlOverrideReadError::MultipleRoots);
    }
    Ok(())
}

fn parse_error(text: &str, byte_position: usize, message: String) -> XmlOverrideReadError {
    let mut position = byte_position.min(text.len());
    while !text.is_char_boundary(position) {
        position -= 1;
    }
    let prefix = &text[..position];
    let line = prefix.bytes().filter(|byte| *byte == b'\n').count() + 1;
    let column = prefix
        .rsplit('\n')
        .next()
        .map(|line| line.chars().count() + 1)
        .unwrap_or(1);
    XmlOverrideReadError::InvalidXml {
        message,
        line,
        column,
    }
}

fn read_parameters(definition: &XmlNode, identity_attribute_name: &str) -> XmlParameterMap {
    let mut parameters = XmlParameterMap::new();
    for attribute in &definition.attributes {
        if ordinal_ignore_case_eq(&attribute.local_name, identity_attribute_name)
            || ordinal_ignore_case_eq(&attribute.local_name, "on_conflict")
        {
            continue;
        }
        parameters.insert(
            format!("@{}", attribute.local_name.to_lowercase()),
            normalize_value(&attribute.value),
        );
    }

    let mut groups: Vec<(String, Vec<&XmlNode>)> = Vec::new();
    for child in definition.elements() {
        let name = child.local_name();
        if let Some((_, values)) = groups
            .iter_mut()
            .find(|(candidate, _)| ordinal_ignore_case_eq(candidate, name))
        {
            values.push(child);
        } else {
            groups.push((name.to_owned(), vec![child]));
        }
    }

    for (name, values) in groups {
        if ordinal_ignore_case_eq(&name, "tags") {
            read_tags(&values, &mut parameters);
            continue;
        }
        let canonical = values
            .iter()
            .map(|element| canonicalize_element(element))
            .collect::<Vec<_>>()
            .join("|");
        parameters.insert(name.to_lowercase(), canonical);
    }
    parameters
}

fn read_tags(tag_elements: &[&XmlNode], parameters: &mut XmlParameterMap) {
    for tags in tag_elements {
        let tokens: Vec<String> = if tags.has_elements() {
            tags.descendants_and_self()
                .flat_map(|element| {
                    element
                        .attributes
                        .iter()
                        .filter(|attribute| attribute.qualified_name == "name")
                        .map(|attribute| attribute.value.clone())
                        .collect::<Vec<_>>()
                })
                .collect()
        } else {
            tags.value()
                .split(',')
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .collect()
        };

        for raw_token in tokens {
            let token = normalize_value(
                raw_token.trim_matches(|character| matches!(character, '"' | '\'' | ' ')),
            );
            if token.is_empty() {
                continue;
            }
            let remove = token.starts_with('-');
            let tag_name = normalize_value(if remove { &token[1..] } else { &token });
            if !tag_name.is_empty() {
                parameters.insert(
                    format!("tags:{}", tag_name.to_lowercase()),
                    if remove { "remove" } else { "add" },
                );
            }
        }
    }
}

fn canonicalize_element(element: &XmlNode) -> String {
    let mut output = String::new();
    let name = element.local_name().to_lowercase();
    output.push('<');
    output.push_str(&name);

    let mut attributes: Vec<&XmlAttribute> = element.attributes.iter().collect();
    attributes.sort_by(|left, right| {
        ordinal_ignore_case_key(&left.local_name).cmp(&ordinal_ignore_case_key(&right.local_name))
    });
    for attribute in attributes {
        output.push(' ');
        output.push_str(&attribute.local_name.to_lowercase());
        output.push('=');
        output.push_str(&normalize_value(&attribute.value));
    }
    output.push('>');

    if element.has_elements() {
        for child in element.elements() {
            output.push_str(&canonicalize_element(child));
        }
    } else {
        output.push_str(&normalize_value(&element.value()));
    }

    output.push_str("</");
    output.push_str(&name);
    output.push('>');
    output
}

fn read_equipment_variants(definition: &XmlNode) -> Option<XmlEquipmentVariants> {
    let lists: Vec<&XmlNode> = definition
        .elements()
        .filter(|element| ordinal_ignore_case_eq(element.local_name(), "variants"))
        .collect();
    if lists.is_empty()
        || lists.iter().any(|list| {
            !list.attributes.is_empty() || (!list.has_elements() && !list.value().trim().is_empty())
        })
    {
        return None;
    }

    let mut rules = Vec::new();
    for rule in lists.iter().flat_map(|list| list.elements()) {
        let conditions: Vec<&XmlNode> = rule.elements().collect();
        let template = rule
            .find_attribute("equip_template")
            .map(|value| value.value.as_str());
        if !ordinal_ignore_case_eq(rule.local_name(), "variant")
            || rule.attributes.len() != 2
            || rule.find_attribute("all").map(|value| value.value.as_str()) != Some("true")
            || template.is_none_or(|value| value.trim().is_empty())
            || conditions.is_empty()
            || conditions.iter().any(|condition| {
                !ordinal_ignore_case_eq(condition.local_name(), "item")
                    || !condition.attributes.is_empty()
                    || condition.has_elements()
                    || condition.value().trim().is_empty()
            })
        {
            return None;
        }

        let items = distinct_ordinal(
            conditions
                .iter()
                .map(|condition| normalize_identity(&condition.value()))
                .collect(),
        );
        rules.push(XmlEquipmentRule {
            equip_template: normalize_identity(template.unwrap()),
            items,
        });
    }
    Some(XmlEquipmentVariants { rules })
}

fn distinct_ordinal(values: Vec<String>) -> Vec<String> {
    let mut result = Vec::new();
    for value in values {
        if !result.iter().any(|existing| existing == &value) {
            result.push(value);
        }
    }
    result
}

fn normalize_identity(value: &str) -> String {
    value
        .trim_matches(|character| matches!(character, ' ' | '\t' | '\r' | '\n'))
        .to_owned()
}

/// Compatibility normalization subset used until the workspace adopts a full
/// Unicode NFKC crate. It covers full-width ASCII and common compatibility
/// symbols, then applies .NET-like Unicode whitespace collapsing.
fn normalize_value(value: &str) -> String {
    let mut output = String::new();
    let mut pending_space = false;
    for character in value.chars() {
        let mapped: Vec<char> = match character {
            '\u{3000}' => vec![' '],
            '\u{ff01}'..='\u{ff5e}' => vec![char::from_u32(character as u32 - 0xfee0).unwrap()],
            '\u{212a}' => vec!['K'],
            '\u{2126}' => vec!['Ω'],
            '\u{212b}' => vec!['Å'],
            '\u{fb00}' => vec!['f', 'f'],
            '\u{fb01}' => vec!['f', 'i'],
            '\u{fb02}' => vec!['f', 'l'],
            '\u{fb03}' => vec!['f', 'f', 'i'],
            '\u{fb04}' => vec!['f', 'f', 'l'],
            '\u{fb05}' | '\u{fb06}' => vec!['s', 't'],
            _ => vec![character],
        };
        for character in mapped {
            if character.is_whitespace() {
                pending_space = !output.is_empty();
            } else {
                if pending_space {
                    output.push(' ');
                    pending_space = false;
                }
                output.push(character);
            }
        }
    }
    output
}

fn ordinal_ignore_case_key(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            let mut uppercase = character.to_uppercase();
            let first = uppercase.next().unwrap_or(character);
            if uppercase.next().is_none() {
                first
            } else {
                character
            }
        })
        .collect()
}

fn ordinal_ignore_case_eq(left: &str, right: &str) -> bool {
    ordinal_ignore_case_key(left) == ordinal_ignore_case_key(right)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(path: &str) -> XmlOverrideSource {
        XmlOverrideSource {
            mod_name: "mod_Test".to_owned(),
            bundle_path: "content\u{5c}bundles\u{5c}base.bundle".to_owned(),
            resource_path: path.to_owned(),
            dlc_name: "dlc_test".to_owned(),
            source_directory: Some("mod_Test".to_owned()),
            origin: Some("test-origin".to_owned()),
            mod_io_id: 123,
        }
    }

    fn parse(xml: &str) -> Result<Vec<XmlOverrideDefinition>, XmlOverrideReadError> {
        read_xml(xml.as_bytes(), &source("dlc/dlc_test/content/items.xml"))
    }

    #[test]
    fn bundle_resource_selection_filters_xml_and_deduplicates_case_insensitively() {
        let paths = select_xml_resource_paths([
            "content/items.xml",
            "readme.txt",
            "CONTENT/ITEMS.XML",
            "dlc/dlc1/other.Xml",
        ]);
        assert_eq!(paths, vec!["content/items.xml", "dlc/dlc1/other.Xml"]);
    }

    #[test]
    fn parses_supported_definition_types_and_ignores_unknown_types() {
        let values = parse(
            r#"<root><definitions><items><item name="Sword"/><item_extension id="Sword"/><unknown name="No"/></items><cards><card id="Card"/></cards></definitions></root>"#,
        )
        .unwrap();
        assert_eq!(values.len(), 3);
        assert_eq!(values[0].key.definition_type, "item");
        assert_eq!(values[1].key.definition_type, "item_extension");
        assert_eq!(values[2].key.definition_type, "card");
    }

    #[test]
    fn identity_attribute_priority_is_name_then_id_then_index() {
        let values = parse(r#"<r><definitions><items><item index="3" id="two" name="one"/></items></definitions></r>"#).unwrap();
        assert_eq!(values[0].key.identity, "one");
    }

    #[test]
    fn skips_missing_or_blank_identity() {
        let values = parse(r#"<r><definitions><items><item/><item name="  "/><item id="ok"/></items></definitions></r>"#).unwrap();
        assert_eq!(values.len(), 1);
        assert_eq!(values[0].key.identity, "ok");
    }

    #[test]
    fn uses_local_names_for_namespaced_definitions() {
        let values = parse(r#"<r:redxml xmlns:r="urn:r"><r:definitions><r:items><r:item name="Sword"><r:damage>2</r:damage></r:item></r:items></r:definitions></r:redxml>"#).unwrap();
        assert_eq!(values[0].key.container, "items");
        assert_eq!(values[0].key.definition_type, "item");
    }

    #[test]
    fn only_reads_a_direct_definitions_child_of_the_root() {
        let values = parse(r#"<root><wrapper><definitions><items><item name="ignored"/></items></definitions></wrapper></root>"#).unwrap();
        assert!(values.is_empty());
    }

    #[test]
    fn reads_conflict_mode_and_parameter_attributes() {
        let values = parse(r#"<r><definitions><items><item name="Sword" on_conflict=" EXTEND " quality="  Fine   Steel  "/></items></definitions></r>"#).unwrap();
        assert_eq!(values[0].conflict_mode, "extend");
        assert_eq!(values[0].parameters.get("@quality"), Some("Fine Steel"));
    }

    #[test]
    fn canonicalizes_child_element_names_attributes_and_spacing() {
        let values = parse(r#"<r><definitions><items><item name="Sword"><Stats><B z=" 2 " a="1">  x   y </B></Stats></item></items></definitions></r>"#).unwrap();
        assert_eq!(
            values[0].parameters.get("stats"),
            Some("<stats><b a=1 z=2>x y</b></stats>")
        );
    }

    #[test]
    fn canonicalization_ignores_attribute_order() {
        let left = parse(r#"<r><definitions><items><item name="Sword"><stat a="1" b="2"/></item></items></definitions></r>"#).unwrap();
        let right = parse(r#"<r><definitions><items><item name="Sword"><stat b="2" a="1"/></item></items></definitions></r>"#).unwrap();
        assert_eq!(
            left[0].parameters.get("stat"),
            right[0].parameters.get("stat")
        );
    }

    #[test]
    fn tags_parse_comma_lists_and_remove_prefixes() {
        let values = parse(r#"<r><definitions><items><item name="Sword"><tags>steel, -quest, 'rare'</tags></item></items></definitions></r>"#).unwrap();
        assert_eq!(values[0].parameters.get("tags:steel"), Some("add"));
        assert_eq!(values[0].parameters.get("tags:quest"), Some("remove"));
        assert_eq!(values[0].parameters.get("tags:rare"), Some("add"));
    }

    #[test]
    fn tags_parse_descendant_name_attributes() {
        let values = parse(r#"<r><definitions><items><item name="Sword"><tags><tag name="steel"><child name="-quest"/></tag></tags></item></items></definitions></r>"#).unwrap();
        assert_eq!(values[0].parameters.get("tags:steel"), Some("add"));
        assert_eq!(values[0].parameters.get("tags:quest"), Some("remove"));
    }

    #[test]
    fn parameters_are_case_insensitive_and_last_same_key_wins() {
        let values = parse(r#"<r><definitions><items><item name="Sword"><Stat>one</Stat><stat>two</stat></item></items></definitions></r>"#).unwrap();
        // C# ReadParameters groups same-key children and joins them with '|'.
        assert_eq!(
            values[0].parameters.get("STAT"),
            Some("<stat>one</stat>|<stat>two</stat>")
        );
    }

    #[test]
    fn parses_empty_equipment_variant_list() {
        let values = parse(r#"<r><definitions><items><item name="Sword"><variants/></item></items></definitions></r>"#).unwrap();
        assert_eq!(
            values[0].equipment_variants,
            Some(XmlEquipmentVariants { rules: vec![] })
        );
    }

    #[test]
    fn parses_equipment_rules_and_deduplicates_item_names_ordinally() {
        let values = parse(r#"<r><definitions><items><item name="Sword"><variants><variant all="true" equip_template="armor"><item>one</item><item>one</item><item>One</item></variant></variants></item></items></definitions></r>"#).unwrap();
        let rules = values[0].equipment_variants.as_ref().unwrap();
        assert_eq!(rules.rules.len(), 1);
        assert_eq!(rules.rules[0].equip_template, "armor");
        assert_eq!(rules.rules[0].items, vec!["one", "One"]);
    }

    #[test]
    fn unsupported_equipment_rule_makes_variants_unknown() {
        let values = parse(r#"<r><definitions><items><item name="Sword"><variants><variant equip_template="armor"><item>one</item></variant></variants></item></items></definitions></r>"#).unwrap();
        assert_eq!(values[0].equipment_variants, None);
    }

    #[test]
    fn variants_with_text_or_attributes_are_unknown() {
        let text = parse(r#"<r><definitions><items><item name="Sword"><variants>unsupported</variants></item></items></definitions></r>"#).unwrap();
        let attrs = parse(r#"<r><definitions><items><item name="Sword"><variants source="x"/></item></items></definitions></r>"#).unwrap();
        assert_eq!(text[0].equipment_variants, None);
        assert_eq!(attrs[0].equipment_variants, None);
    }

    #[test]
    fn mounted_dlc_context_is_extracted_from_slash_and_backslash_paths() {
        assert_eq!(
            get_mounted_dlc_name("dlc/DLC1/content/a.xml").as_deref(),
            Some("DLC1")
        );
        assert_eq!(
            get_mounted_dlc_name("DLC\\DLC2\\content\\a.xml").as_deref(),
            Some("DLC2")
        );
        assert_eq!(get_mounted_dlc_name("content/a.xml"), None);
    }

    #[test]
    fn new_game_plus_context_is_path_based_and_case_insensitive() {
        assert_eq!(
            get_xml_context("dlc/dlc_new_game_plus/content/a.xml"),
            "New Game+"
        );
        assert_eq!(get_xml_context("content/a.xml"), "Normal");
    }

    #[test]
    fn source_metadata_is_retained_and_mounted_dlc_overrides_template() {
        let template = source("old.xml");
        let batch = read_resources(
            [XmlOverrideResource::new(
                "dlc/dlc_alt/content/a.xml",
                br#"<r><definitions><items><item name="Sword"/></items></definitions></r>"#
                    .to_vec(),
            )],
            &template,
        );
        assert_eq!(
            batch.definitions[0].source.resource_path,
            "dlc/dlc_alt/content/a.xml"
        );
        assert_eq!(batch.definitions[0].source.dlc_name, "dlc_alt");
        assert_eq!(batch.definitions[0].source.mod_name, "mod_Test");
    }

    #[test]
    fn read_resources_filters_non_xml_and_deduplicates_paths_case_insensitively() {
        let template = source("base.xml");
        let batch = read_resources(
            [
                XmlOverrideResource::new("items.xml", b"<r/>".to_vec()),
                XmlOverrideResource::new("ITEMS.XML", b"<r><definitions/></r>".to_vec()),
                XmlOverrideResource::new("readme.txt", b"not xml".to_vec()),
            ],
            &template,
        );
        assert!(batch.issues.is_empty());
        assert!(batch.definitions.is_empty());
    }

    #[test]
    fn best_effort_resources_keep_good_definitions_and_report_bad_resource() {
        let template = source("base.xml");
        let batch = read_resources(
            [
                XmlOverrideResource::new(
                    "good.xml",
                    b"<r><definitions><items><item name=\"A\"/></items></definitions></r>".to_vec(),
                ),
                XmlOverrideResource::new("bad.xml", b"<r><definitions>".to_vec()),
            ],
            &template,
        );
        assert_eq!(batch.definitions.len(), 1);
        assert_eq!(batch.issues.len(), 1);
        assert_eq!(batch.issues[0].source.resource_path, "bad.xml");
    }

    #[test]
    fn strict_resources_stop_at_first_bad_resource() {
        let template = source("base.xml");
        let result = read_resources_strict(
            [
                XmlOverrideResource::new("bad.xml", b"<r>".to_vec()),
                XmlOverrideResource::new("good.xml", b"<r/>".to_vec()),
            ],
            &template,
        );
        assert!(result.is_err());
        assert_eq!(result.unwrap_err().source.resource_path, "bad.xml");
    }

    #[test]
    fn rejects_dtd_processing() {
        let result = parse(r#"<!DOCTYPE r [<!ENTITY x "y">]><r><definitions/></r>"#);
        assert_eq!(result.unwrap_err(), XmlOverrideReadError::DtdProhibited);
    }

    #[test]
    fn rejects_invalid_utf8_and_unsupported_encodings() {
        let mut invalid = vec![0xff, 0xfe, 0x00];
        assert!(matches!(
            read_xml(&invalid, &source("x.xml")),
            Err(XmlOverrideReadError::InvalidEncoding(_))
        ));
        invalid = b"<?xml version='1.0' encoding='windows-1252'?><r/>".to_vec();
        assert!(matches!(
            read_xml(&invalid, &source("x.xml")),
            Err(XmlOverrideReadError::UnsupportedEncoding(_))
        ));
    }

    #[test]
    fn accepts_utf8_bom_alias_and_utf16_bom() {
        let xml = "<?xml version=\"1.0\" encoding=\"UTF8-BOM\"?><r><definitions><items><item name=\"A\"/></items></definitions></r>";
        let mut utf8 = vec![0xef, 0xbb, 0xbf];
        utf8.extend_from_slice(xml.as_bytes());
        assert_eq!(read_xml(&utf8, &source("x.xml")).unwrap().len(), 1);

        let utf16_text = "<?xml version=\"1.0\" encoding=\"utf-16\"?><r><definitions><items><item name=\"A\"/></items></definitions></r>";
        let mut utf16 = vec![0xff, 0xfe];
        for unit in utf16_text.encode_utf16() {
            utf16.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(read_xml(&utf16, &source("x.xml")).unwrap().len(), 1);
    }

    #[test]
    fn accepts_repeated_stackable_only_at_the_exact_game_item_path() {
        let allowed = parse(r#"<redxml><definitions><items><item name="Sword" stackable="1" stackable="2"/></items></definitions></redxml>"#).unwrap();
        assert_eq!(allowed.len(), 1);
        let rejected = parse(
            r#"<redxml><definitions><items><item name="Sword" name="Other"/></items></definitions></redxml>"#,
        );
        assert!(matches!(
            rejected,
            Err(XmlOverrideReadError::DuplicateAttribute(_))
        ));
        let wrong_path = parse(
            r#"<root><definitions><items><item name="Sword" stackable="1" stackable="2"/></items></definitions></root>"#,
        );
        assert!(matches!(
            wrong_path,
            Err(XmlOverrideReadError::DuplicateAttribute(_))
        ));
    }

    #[test]
    fn declaration_order_is_local_to_each_resource() {
        let values = parse(
            r#"<r><definitions><items><item name="A"/><item name="B"/></items></definitions></r>"#,
        )
        .unwrap();
        assert_eq!(values[0].declaration_order, Some(0));
        assert_eq!(values[1].declaration_order, Some(1));
    }

    #[test]
    fn compatibility_normalization_covers_fullwidth_ascii_and_common_ligatures() {
        assert_eq!(normalize_value("ＡＢＣ　ﬁ"), "ABC fi");
    }

    #[test]
    fn identity_trimming_is_ascii_only_and_preserves_unicode_distinctions() {
        assert_eq!(normalize_identity(" \tSword\r\n"), "Sword");
        assert_eq!(
            normalize_identity("\u{00a0}Sword\u{00a0}"),
            "\u{00a0}Sword\u{00a0}"
        );
    }

    #[test]
    fn malformed_closing_tags_report_a_location() {
        let result = parse("<r>\n<definitions></r>");
        assert!(matches!(
            result,
            Err(XmlOverrideReadError::InvalidXml { line: 2, .. })
        ));
    }
}
