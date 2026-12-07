//! `XmlCoverage/XmlCoverageModels.cs` and `XmlCoverage/XmlCoverageAnalyzer.cs`
//! — check whether merged XML preserves each source's changes to vanilla.
//! Request review when the comparison cannot establish the result.
//!
//! The C# analyzer parses with `System.Xml.Linq` through `GameXmlReader`; the
//! Rust engine builds the same expanded-name element tree with `quick-xml`,
//! keeps whitespace text nodes and detects the same unsupported constructs.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use quick_xml::events::Event;
use quick_xml::name::QName;
use quick_xml::NsReader;

use crate::mod_file_categories as categories;

pub const DEFAULT_MAX_CHARACTERS_IN_DOCUMENT: u64 = 256 * 1024 * 1024;
pub const DEFAULT_MAX_ELEMENT_DEPTH: usize = 256;
const OCCURRENCE_SEPARATOR: char = '\u{1f}';
const STABLE_IDENTITY_ATTRIBUTES: [&str; 3] = ["name", "id", "key"];
const XML_NAMESPACE: &str = "http://www.w3.org/XML/1998/namespace";

/// `XmlCoverageStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XmlCoverageStatus {
    Covered,
    ReviewRequired,
    NotCovered,
}

/// `XmlCoverageFinding`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlCoverageFinding {
    pub source_path: String,
    pub location: String,
    pub status: XmlCoverageStatus,
    pub message: String,
}

impl XmlCoverageFinding {
    fn new(source_path: &str, location: &str, status: XmlCoverageStatus, message: &str) -> Self {
        Self {
            source_path: source_path.to_owned(),
            location: if location.trim().is_empty() {
                "/".to_owned()
            } else {
                location.to_owned()
            },
            status,
            message: message.to_owned(),
        }
    }
}

/// `XmlCoverageSourceResult`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlCoverageSourceResult {
    pub source_path: String,
    pub status: XmlCoverageStatus,
    pub findings: Vec<XmlCoverageFinding>,
}

impl XmlCoverageSourceResult {
    fn new(source_path: &str, findings: Vec<XmlCoverageFinding>) -> Self {
        let status =
            XmlCoverageResult::combine_status(findings.iter().map(|finding| finding.status));
        Self {
            source_path: source_path.to_owned(),
            status,
            findings,
        }
    }
}

/// `XmlCoverageResult`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlCoverageResult {
    pub vanilla_path: String,
    pub candidate_winner_path: String,
    pub status: XmlCoverageStatus,
    pub source_results: Vec<XmlCoverageSourceResult>,
}

impl XmlCoverageResult {
    pub fn is_covered(&self) -> bool {
        self.status == XmlCoverageStatus::Covered
    }

    pub fn findings(&self) -> Vec<XmlCoverageFinding> {
        self.source_results
            .iter()
            .flat_map(|source| source.findings.iter().cloned())
            .collect()
    }

    /// `XmlCoverageResult.CombineStatus`.
    pub fn combine_status<'a>(
        statuses: impl Iterator<Item = XmlCoverageStatus>,
    ) -> XmlCoverageStatus {
        let mut result = XmlCoverageStatus::Covered;
        for status in statuses {
            if status == XmlCoverageStatus::NotCovered {
                return XmlCoverageStatus::NotCovered;
            }
            if status == XmlCoverageStatus::ReviewRequired {
                result = XmlCoverageStatus::ReviewRequired;
            }
        }
        result
    }
}

/// A parsed document node: elements with expanded names, text nodes and
/// processing instructions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoverageNode {
    Element(CoverageElement),
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverageElement {
    pub name: String,
    pub attributes: Vec<(String, String)>,
    pub children: Vec<CoverageNode>,
    /// The nearest strict-ancestor `xml:space` decision, resolved during
    /// parsing like the C# ancestor walk.
    pub inherited_space_preserve: bool,
}

impl CoverageElement {
    pub fn elements(&self) -> Vec<&CoverageElement> {
        self.children
            .iter()
            .filter_map(|node| match node {
                CoverageNode::Element(element) => Some(element),
                CoverageNode::Text(_) => None,
            })
            .collect()
    }

    pub fn text_nodes(&self) -> Vec<&str> {
        self.children
            .iter()
            .filter_map(|node| match node {
                CoverageNode::Text(text) => Some(text.as_str()),
                CoverageNode::Element(_) => None,
            })
            .collect()
    }

    fn attribute(&self, namespace: Option<&str>, local: &str) -> Option<&str> {
        let wanted = expanded_name(namespace, local);
        self.attributes
            .iter()
            .find(|(name, _)| name == &wanted)
            .map(|(_, value)| value.as_str())
    }

    /// The first attribute with the given local name regardless of namespace.
    fn attribute_by_local(&self, local: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(name, _)| local_name_of(name).eq_ignore_ascii_case(local))
            .map(|(_, value)| value.as_str())
    }

    fn attributes_without_declarations(&self) -> impl Iterator<Item = (&String, &String)> {
        self.attributes
            .iter()
            .filter(|(name, _)| !is_namespace_declaration(name))
            .map(|(name, value)| (name, value))
    }
}

fn expanded_name(namespace: Option<&str>, local: &str) -> String {
    match namespace {
        Some(namespace) if !namespace.is_empty() => {
            format!("{{{}}}{local}", namespace)
        }
        _ => local.to_owned(),
    }
}

fn local_name_of(name: &str) -> &str {
    match name.rfind('}') {
        Some(index) => &name[index + 1..],
        None => name,
    }
}

fn is_namespace_declaration(name: &str) -> bool {
    name.starts_with("xmlns") && (name.len() == 5 || name.as_bytes().get(5) == Some(&b':'))
}

/// `ParsedXml` with the unsupported-construct detection.
#[derive(Debug, Clone)]
struct ParsedXml {
    root: CoverageElement,
    unsupported_construct: Option<String>,
}

/// `GameplayItemXml.RetainFirstStackable`: the game's XML can repeat
/// attributes, which a standard parser rejects. Blank every repeated
/// `stackable` attribute on `redxml/definitions/items/item` so the first
/// value survives, exactly as the game reads it.
pub fn retain_first_stackable(text: &str) -> Option<String> {
    struct Scan<'text> {
        text: &'text [char],
        result: Vec<char>,
        path: Vec<String>,
        position: usize,
        changed: bool,
    }

    impl<'text> Scan<'text> {
        fn skip_to(&mut self, marker: &str, from: usize) -> bool {
            let marker_chars: Vec<char> = marker.chars().collect();
            let mut index = from;
            while index + marker_chars.len() <= self.text.len() {
                if self.text[index..index + marker_chars.len()] == marker_chars[..] {
                    self.position = index + marker_chars.len();
                    return true;
                }
                index += 1;
            }
            false
        }

        fn skip_white_space(&mut self) {
            while self.position < self.text.len() && self.text[self.position].is_whitespace() {
                self.position += 1;
            }
        }

        fn read_name(&mut self) -> String {
            let from = self.position;
            while self.position < self.text.len()
                && (self.text[self.position].is_alphanumeric()
                    || matches!(self.text[self.position], '_' | ':' | '-' | '.'))
            {
                self.position += 1;
            }
            self.text[from..self.position].iter().collect()
        }

        fn blank_from(&mut self, start: usize) {
            for index in start..self.position {
                if !matches!(self.result[index], '\r' | '\n') {
                    self.result[index] = ' ';
                }
            }
            self.changed = true;
        }

        fn read_attribute(&mut self) -> Option<String> {
            let attribute = self.read_name();
            self.skip_white_space();
            if attribute.is_empty()
                || self.position >= self.text.len()
                || self.text[self.position] != '='
            {
                self.position += 1;
                return None;
            }
            self.position += 1;
            self.skip_white_space();
            if self.position >= self.text.len() {
                return None;
            }
            let quote = self.text[self.position];
            if quote != '\'' && quote != '"' {
                return None;
            }
            self.position += 1;
            let mut end = self.position;
            while end < self.text.len() && self.text[end] != quote {
                end += 1;
            }
            if end >= self.text.len() {
                return None;
            }
            self.position = end + 1;
            Some(attribute)
        }

        fn read_opening_tag(&mut self) -> bool {
            let name = self.read_name();
            let is_item = name == "item"
                && self.path.len() == 3
                && self.path[0] == "redxml"
                && self.path[1] == "definitions"
                && self.path[2] == "items";
            let mut seen_stackable = false;

            if name.is_empty() {
                return false;
            }

            while self.position < self.text.len() {
                let attribute_start = self.position;
                self.skip_white_space();

                if self.position + 1 < self.text.len()
                    && self.text[self.position] == '/'
                    && self.text[self.position + 1] == '>'
                {
                    self.position += 2;
                    return true;
                }

                if self.position < self.text.len() && self.text[self.position] == '>' {
                    self.position += 1;
                    self.path.push(name.clone());
                    return true;
                }

                if attribute_start == self.position {
                    return false;
                }
                let Some(attribute) = self.read_attribute() else {
                    return false;
                };

                if is_item && attribute == "stackable" {
                    if seen_stackable {
                        self.blank_from(attribute_start);
                    }
                    seen_stackable = true;
                }
            }

            false
        }

        fn read_closing_tag(&mut self) -> bool {
            self.position += 1;
            let name = self.read_name();
            if name.is_empty() {
                return false;
            }
            self.skip_white_space();
            if self.position >= self.text.len() || self.text[self.position] != '>' {
                self.position += 1;
                return false;
            }
            self.position += 1;
            if self.path.is_empty()
                || self.path.last().map(|value| value.as_str()) != Some(name.as_str())
            {
                return false;
            }
            self.path.pop();
            true
        }

        fn read_markup(&mut self, start: usize) -> bool {
            let rest: String = self.text[start..].iter().collect();
            if rest.starts_with("<!--") {
                return self.skip_to("-->", start + 4);
            }
            if rest.starts_with("<![CDATA[") {
                return self.skip_to("]]>", start + 9);
            }
            if self.position < self.text.len() && self.text[self.position] == '?' {
                return self.skip_to("?>", self.position + 1);
            }
            if self.position >= self.text.len() || self.text[self.position] == '!' {
                return false;
            }
            if self.text[self.position] == '/' {
                self.read_closing_tag()
            } else {
                self.read_opening_tag()
            }
        }

        fn run(&mut self) -> Option<String> {
            while self.position < self.text.len() {
                if self.text[self.position] == '<' {
                    let start = self.position;
                    self.position += 1;
                    if !self.read_markup(start) {
                        return None;
                    }
                } else {
                    self.position += 1;
                }
            }

            if self.changed && self.path.is_empty() {
                Some(self.result.iter().collect())
            } else {
                None
            }
        }
    }

    let chars: Vec<char> = text.chars().collect();
    let mut scan = Scan {
        text: &chars,
        result: chars.clone(),
        path: Vec::new(),
        position: 0,
        changed: false,
    };
    scan.run()
}

/// The analyzer loader: secure limits, encoding detection and the repeated
/// `stackable` recovery (`GameXmlReader.Load`).
fn try_load(
    path: &Path,
    max_characters_in_document: u64,
    max_element_depth: usize,
) -> Result<ParsedXml, String> {
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    if bytes.len() as u64 > max_characters_in_document {
        return Err(format!(
            "Document size {0} exceeds the configured limit {1}.",
            bytes.len(),
            max_characters_in_document
        ));
    }

    crate::game_xml_reader::load(&bytes, max_characters_in_document, |text| {
        if text.contains("<!DOCTYPE") || text.contains("<!ENTITY") {
            return Err("DTD processing is prohibited.".to_owned());
        }

        parse_document(text, max_element_depth)
    })
}

/// Build the element tree with expanded names. Namespace prefixes resolve
/// through `quick-xml`'s resolver; every text node is preserved.
fn parse_document(text: &str, max_element_depth: usize) -> Result<ParsedXml, String> {
    let mut reader = NsReader::from_str(text);
    reader.config_mut().trim_text(false);
    let mut stack: Vec<CoverageElement> = Vec::new();
    let mut preserve_stack: Vec<bool> = Vec::new();
    let mut root: Option<CoverageElement> = None;
    let mut unsupported_construct: Option<String> = None;
    let mut pending_text = String::new();

    let resolve_space = |attributes: &[(String, String)], inherited: bool| -> bool {
        attributes
            .iter()
            .find(|(name, _)| name == &expanded_name(Some(XML_NAMESPACE), "space"))
            .map(|(_, value)| value == "preserve")
            .unwrap_or(inherited)
    };

    loop {
        let (_namespace, event) = reader
            .read_resolved_event()
            .map_err(|error| quick_xml_error_message(&error))?;

        match event {
            Event::Start(start) => {
                flush_text(&mut stack, &mut pending_text);
                let (namespace, local) = reader.resolver().resolve_element(start.name());
                let mut attributes: Vec<(String, String)> = Vec::new();
                for attribute in start.attributes().with_checks(false) {
                    let attribute = attribute.map_err(|error| error.to_string())?;
                    let (attribute_ns, attribute_local) =
                        reader.resolver().resolve_attribute(attribute.key);
                    let value = attribute
                        .decode_and_unescape_value(reader.decoder())
                        .map_err(|error| quick_xml_error_message(&error))?
                        .into_owned();
                    attributes.push((
                        expanded_name(
                            resolve_namespace_text(&attribute_ns).as_deref(),
                            &String::from_utf8_lossy(attribute_local.as_ref()),
                        ),
                        value,
                    ));
                }
                let inherited = preserve_stack.last().copied().unwrap_or(false);
                preserve_stack.push(resolve_space(&attributes, inherited));
                stack.push(CoverageElement {
                    name: expanded_name(
                        resolve_namespace_text(&namespace).as_deref(),
                        &String::from_utf8_lossy(local.as_ref()),
                    ),
                    inherited_space_preserve: inherited,
                    attributes,
                    children: Vec::new(),
                });
            }
            Event::Empty(start) => {
                flush_text(&mut stack, &mut pending_text);
                let (namespace, local) = reader.resolver().resolve_element(start.name());
                let mut attributes: Vec<(String, String)> = Vec::new();
                for attribute in start.attributes().with_checks(false) {
                    let attribute = attribute.map_err(|error| error.to_string())?;
                    let (attribute_ns, attribute_local) =
                        reader.resolver().resolve_attribute(attribute.key);
                    let value = attribute
                        .decode_and_unescape_value(reader.decoder())
                        .map_err(|error| quick_xml_error_message(&error))?
                        .into_owned();
                    attributes.push((
                        expanded_name(
                            resolve_namespace_text(&attribute_ns).as_deref(),
                            &String::from_utf8_lossy(attribute_local.as_ref()),
                        ),
                        value,
                    ));
                }
                let element = CoverageElement {
                    name: expanded_name(
                        resolve_namespace_text(&namespace).as_deref(),
                        &String::from_utf8_lossy(local.as_ref()),
                    ),
                    inherited_space_preserve: preserve_stack.last().copied().unwrap_or(false),
                    attributes,
                    children: Vec::new(),
                };
                if let Some(top) = stack.last_mut() {
                    top.children.push(CoverageNode::Element(element));
                } else if root.is_none() {
                    root = Some(element);
                }
            }
            Event::End(_) => {
                flush_text(&mut stack, &mut pending_text);
                preserve_stack.pop();
                let element = stack.pop().ok_or("Unexpected closing element.")?;
                if let Some(top) = stack.last_mut() {
                    top.children.push(CoverageNode::Element(element));
                } else if root.is_none() {
                    root = Some(element);
                } else {
                    return Err("Multiple root elements.".to_owned());
                }
            }
            Event::Text(text_event) => {
                let decoded = text_event
                    .decode()
                    .map_err(|error| error.to_string())?
                    .into_owned();
                pending_text.push_str(&decoded);
            }
            Event::CData(bytes) => {
                let decoded = String::from_utf8_lossy(&bytes).into_owned();
                pending_text.push_str(&decoded);
            }
            Event::PI(bytes) => {
                let content = String::from_utf8_lossy(&bytes).into_owned();
                let target = content
                    .split(|character: char| character.is_whitespace())
                    .next()
                    .unwrap_or_default()
                    .to_owned();
                if unsupported_construct.is_none() {
                    unsupported_construct = Some(format!("processing instruction '{target}'"));
                }
            }
            Event::Comment(_) => {}
            Event::Decl(_) => {}
            Event::DocType(_) => {
                return Err("DTD processing is prohibited.".to_owned());
            }
            Event::GeneralRef(_) => {
                return Err("Undefined entity references are not supported.".to_owned());
            }
            Event::Eof => break,
        }
    }

    if !stack.is_empty() {
        return Err("Unexpected end of document.".to_owned());
    }

    let root = match root {
        Some(root) => root,
        None => return Err("The document has no root element.".to_owned()),
    };

    let max_depth = measure_depth(&root);
    if max_depth > max_element_depth {
        return Err(format!(
            "Element depth {0} exceeds the configured limit {1}.",
            max_depth, max_element_depth
        ));
    }

    Ok(ParsedXml {
        root,
        unsupported_construct,
    })
}

fn flush_text(stack: &mut Vec<CoverageElement>, pending: &mut String) {
    if !pending.is_empty() {
        if let Some(top) = stack.last_mut() {
            top.children
                .push(CoverageNode::Text(std::mem::take(pending)));
        }
    }
}

/// `ResolveResult` to the expanded namespace text; `Unbound` means no
/// namespace.
fn resolve_namespace_text(namespace: &quick_xml::name::ResolveResult<'_>) -> Option<String> {
    match namespace {
        quick_xml::name::ResolveResult::Bound(namespace) => {
            Some(String::from_utf8_lossy(namespace.as_ref()).into_owned())
        }
        _ => None,
    }
}

fn quick_xml_error_message(error: &quick_xml::Error) -> String {
    match error {
        quick_xml::Error::Syntax(_) | quick_xml::Error::IllFormed(_) => {
            "The document is not well-formed XML.".to_owned()
        }
        _ => error.to_string(),
    }
}

/// Resolve the namespace URI for an element or attribute name. Attribute
/// names without a prefix have no namespace.

/// `XmlCoverageAnalyzer.MeasureDepth`: an explicit stack so deeply nested
/// XML cannot exhaust the call stack.
fn measure_depth(root: &CoverageElement) -> usize {
    let mut maximum = 0usize;
    let mut pending: Vec<(&CoverageElement, usize)> = vec![(root, 1)];

    while let Some((element, depth)) = pending.pop() {
        maximum = maximum.max(depth);
        for child in element.elements() {
            pending.push((child, depth + 1));
        }
    }

    maximum
}

/// `IdentityPlan`: match repeated element names by a stable identity.
/// Ambiguous matches require review.
#[derive(Debug, Clone, PartialEq, Eq)]
enum IdentityKind {
    Keyed,
    Singleton,
    Ambiguous,
}

#[derive(Debug, Clone)]
struct IdentityPlan {
    kind: IdentityKind,
    attribute_name: Option<String>,
    uses_occurrence_ordinal: bool,
    reason: String,
}

impl IdentityPlan {
    fn keyed(attribute_name: &str, uses_occurrence_ordinal: bool) -> Self {
        Self {
            kind: IdentityKind::Keyed,
            attribute_name: Some(attribute_name.to_owned()),
            uses_occurrence_ordinal,
            reason: String::new(),
        }
    }

    fn singleton() -> Self {
        Self {
            kind: IdentityKind::Singleton,
            attribute_name: None,
            uses_occurrence_ordinal: false,
            reason: String::new(),
        }
    }

    fn ambiguous(reason: &str) -> Self {
        Self {
            kind: IdentityKind::Ambiguous,
            attribute_name: None,
            uses_occurrence_ordinal: false,
            reason: reason.to_owned(),
        }
    }
}

/// `XmlCoverageAnalyzer`.
pub struct XmlCoverageAnalyzer {
    max_characters_in_document: u64,
    max_element_depth: usize,
}

impl XmlCoverageAnalyzer {
    pub fn new(max_characters_in_document: u64, max_element_depth: usize) -> Result<Self, String> {
        if max_characters_in_document == 0 {
            return Err("maxCharactersInDocument must be positive.".to_owned());
        }
        if max_element_depth == 0 {
            return Err("maxElementDepth must be positive.".to_owned());
        }

        Ok(Self {
            max_characters_in_document,
            max_element_depth,
        })
    }

    /// `XmlCoverageAnalyzer.AnalyzeFiles`.
    pub fn analyze_files(
        &self,
        vanilla_path: &str,
        candidate_winner_path: &str,
        source_paths: &[String],
    ) -> Result<XmlCoverageResult, String> {
        if source_paths.is_empty() {
            return Err("At least one source XML file is required.".to_owned());
        }

        let vanilla = try_load(
            Path::new(vanilla_path),
            self.max_characters_in_document,
            self.max_element_depth,
        )
        .ok();
        let winner = try_load(
            Path::new(candidate_winner_path),
            self.max_characters_in_document,
            self.max_element_depth,
        )
        .ok();
        let mut source_results: Vec<XmlCoverageSourceResult> = Vec::new();

        for source_path in source_paths {
            let mut findings: Vec<XmlCoverageFinding> = Vec::new();

            if vanilla.is_none() {
                findings.push(review_finding(
                    source_path,
                    "/",
                    &format!(
                        "Vanilla XML could not be analyzed securely: {0}",
                        try_load(
                            Path::new(vanilla_path),
                            self.max_characters_in_document,
                            self.max_element_depth
                        )
                        .err()
                        .unwrap_or_default()
                    ),
                ));
            }

            if winner.is_none() {
                findings.push(review_finding(
                    source_path,
                    "/",
                    &format!(
                        "Candidate winner XML could not be analyzed securely: {0}",
                        try_load(
                            Path::new(candidate_winner_path),
                            self.max_characters_in_document,
                            self.max_element_depth
                        )
                        .err()
                        .unwrap_or_default()
                    ),
                ));
            }

            let source = try_load(
                Path::new(source_path),
                self.max_characters_in_document,
                self.max_element_depth,
            );

            if let Err(error) = &source {
                findings.push(review_finding(
                    source_path,
                    "/",
                    &format!("Source XML could not be analyzed securely: {0}", error),
                ));
            }

            if let (Some(vanilla), Some(winner), Ok(source)) = (&vanilla, &winner, &source) {
                self.analyze_document(vanilla, winner, source, source_path, &mut findings);
            }

            if findings.is_empty() {
                findings.push(covered_finding(
                    source_path,
                    "/",
                    "The source has no semantic changes relative to vanilla.",
                ));
            }

            source_results.push(XmlCoverageSourceResult::new(source_path, findings));
        }

        Ok(XmlCoverageResult {
            vanilla_path: normalize_required_path(vanilla_path)?,
            candidate_winner_path: normalize_required_path(candidate_winner_path)?,
            status: XmlCoverageResult::combine_status(
                source_results.iter().map(|source| source.status),
            ),
            source_results,
        })
    }

    /// `XmlCoverageAnalyzer.AnalyzeDocument`.
    fn analyze_document(
        &self,
        vanilla: &ParsedXml,
        winner: &ParsedXml,
        source: &ParsedXml,
        source_path: &str,
        findings: &mut Vec<XmlCoverageFinding>,
    ) {
        if let Some(unsupported) = &vanilla.unsupported_construct {
            findings.push(review_finding(
                source_path,
                "/",
                &format!(
                    "Vanilla XML uses an unsupported construct: {0}",
                    unsupported
                ),
            ));
            return;
        }

        if let Some(unsupported) = &winner.unsupported_construct {
            findings.push(review_finding(
                source_path,
                "/",
                &format!(
                    "Candidate winner XML uses an unsupported construct: {0}",
                    unsupported
                ),
            ));
            return;
        }

        if let Some(unsupported) = &source.unsupported_construct {
            findings.push(review_finding(
                source_path,
                "/",
                &format!("Source XML uses an unsupported construct: {0}", unsupported),
            ));
            return;
        }

        let vanilla_root = &vanilla.root;
        let source_root = &source.root;
        let winner_root = &winner.root;
        let root_path = format!("/{0}", display_name(&source_root.name));

        if source_root.name != vanilla_root.name {
            findings.push(review_finding(
                source_path,
                &root_path,
                "The source replaces the document root; root topology changes require review.",
            ));
            return;
        }

        if winner_root.name != source_root.name {
            findings.push(not_covered_finding(
                source_path,
                &root_path,
                "The candidate winner has a different document root.",
            ));
            return;
        }

        self.analyze_element(
            vanilla_root,
            source_root,
            winner_root,
            &root_path,
            source_path,
            findings,
        );
    }

    /// `XmlCoverageAnalyzer.AnalyzeElement`: mixed text and child elements
    /// need review because this comparison cannot establish their combined
    /// meaning.
    fn analyze_element(
        &self,
        vanilla: &CoverageElement,
        source: &CoverageElement,
        winner: &CoverageElement,
        path: &str,
        source_path: &str,
        findings: &mut Vec<XmlCoverageFinding>,
    ) {
        if semantically_equal(vanilla, source) {
            return;
        }

        if has_mixed_content(vanilla) || has_mixed_content(source) {
            findings.push(review_finding(
                source_path,
                path,
                "Changed mixed text-and-element content cannot be matched safely.",
            ));
            return;
        }

        analyze_attributes(vanilla, source, winner, path, source_path, findings);
        analyze_direct_text(vanilla, source, winner, path, source_path, findings);
        self.analyze_children(vanilla, source, winner, path, source_path, findings);
    }

    /// `XmlCoverageAnalyzer.AnalyzeChildren`.
    fn analyze_children(
        &self,
        vanilla: &CoverageElement,
        source: &CoverageElement,
        winner: &CoverageElement,
        path: &str,
        source_path: &str,
        findings: &mut Vec<XmlCoverageFinding>,
    ) {
        let vanilla_children = vanilla.elements();
        let source_children = source.elements();
        let winner_children = winner.elements();

        if semantic_sequence_equal(&vanilla_children, &source_children) {
            return;
        }

        // Distinct expanded names ordered by their ordinal string.
        let mut names: Vec<String> = Vec::new();
        for child in vanilla_children.iter().chain(source_children.iter()) {
            if !names.contains(&child.name) {
                names.push(child.name.clone());
            }
        }
        names.sort();

        let mut plans: HashMap<String, IdentityPlan> = HashMap::new();

        for name in &names {
            let vanilla_group: Vec<&CoverageElement> = vanilla_children
                .iter()
                .copied()
                .filter(|child| &child.name == name)
                .collect();
            let source_group: Vec<&CoverageElement> = source_children
                .iter()
                .copied()
                .filter(|child| &child.name == name)
                .collect();
            let winner_group: Vec<&CoverageElement> = winner_children
                .iter()
                .copied()
                .filter(|child| &child.name == name)
                .collect();
            let plan = select_identity_plan(&vanilla_group, &source_group, &winner_group);

            self.analyze_child_group(
                &vanilla_group,
                &source_group,
                &winner_group,
                &plan,
                path,
                source_path,
                findings,
            );
            plans.insert(name.clone(), plan);
        }

        analyze_topology(
            &vanilla_children,
            &source_children,
            &winner_children,
            &plans,
            path,
            source_path,
            findings,
        );
    }

    /// `XmlCoverageAnalyzer.AnalyzeChildGroup`.
    fn analyze_child_group(
        &self,
        vanilla: &[&CoverageElement],
        source: &[&CoverageElement],
        winner: &[&CoverageElement],
        plan: &IdentityPlan,
        parent_path: &str,
        source_path: &str,
        findings: &mut Vec<XmlCoverageFinding>,
    ) {
        if semantic_sequence_equal(vanilla, source) {
            return;
        }

        let element_name = display_name(
            &source
                .first()
                .unwrap_or_else(|| vanilla.first().expect("non-empty group"))
                .name,
        );
        let group_path = format!("{0}/{1}", parent_path, element_name);
        let winner_exactly_matches_source = semantic_sequence_equal(source, winner);

        if plan.kind == IdentityKind::Ambiguous {
            if winner_exactly_matches_source && all_semantically_equal(source) {
                findings.push(covered_finding(
                    source_path,
                    &group_path,
                    "The candidate winner contains the source's exact group of indistinguishable repeated children.",
                ));
            } else {
                findings.push(review_finding(source_path, &group_path, &plan.reason));
            }
            return;
        }

        if winner_exactly_matches_source {
            findings.push(covered_finding(
                source_path,
                &group_path,
                "The candidate winner contains the source's exact changed child group.",
            ));
        } else if plan.kind == IdentityKind::Singleton {
            self.analyze_singleton(vanilla, source, winner, &group_path, source_path, findings);
        } else {
            self.analyze_keyed_group(
                vanilla,
                source,
                winner,
                plan,
                parent_path,
                &element_name,
                source_path,
                findings,
            );
        }
    }

    /// `XmlCoverageAnalyzer.AnalyzeSingleton`.
    fn analyze_singleton(
        &self,
        vanilla: &[&CoverageElement],
        source: &[&CoverageElement],
        winner: &[&CoverageElement],
        group_path: &str,
        source_path: &str,
        findings: &mut Vec<XmlCoverageFinding>,
    ) {
        let vanilla_element = vanilla.first().copied().filter(|_| vanilla.len() == 1);
        let source_element = source.first().copied().filter(|_| source.len() == 1);
        let winner_element = winner.first().copied().filter(|_| winner.len() == 1);

        if vanilla_element.is_none() && source_element.is_some() {
            findings.push(review_finding(
                source_path,
                group_path,
                "The source inserts an unkeyed element; positional identity is not safe.",
            ));
        } else if vanilla_element.is_some() && source_element.is_none() {
            findings.push(if winner_element.is_none() {
                covered_finding(
                    source_path,
                    group_path,
                    "The candidate winner preserves the source element deletion.",
                )
            } else {
                not_covered_finding(
                    source_path,
                    group_path,
                    "The candidate winner still contains an element deleted by the source.",
                )
            });
        } else if let (Some(vanilla_element), Some(source_element)) =
            (vanilla_element, source_element)
        {
            match winner_element {
                None => findings.push(not_covered_finding(
                    source_path,
                    group_path,
                    "The candidate winner is missing an element changed by the source.",
                )),
                Some(winner_element) => self.analyze_element(
                    vanilla_element,
                    source_element,
                    winner_element,
                    group_path,
                    source_path,
                    findings,
                ),
            }
        }
    }

    /// `XmlCoverageAnalyzer.AnalyzeKeyedGroup`.
    fn analyze_keyed_group(
        &self,
        vanilla: &[&CoverageElement],
        source: &[&CoverageElement],
        winner: &[&CoverageElement],
        plan: &IdentityPlan,
        parent_path: &str,
        element_name: &str,
        source_path: &str,
        findings: &mut Vec<XmlCoverageFinding>,
    ) {
        let attribute_name = plan.attribute_name.as_deref().expect("keyed plan");
        let vanilla_by_key = index_by_key(vanilla, attribute_name, plan.uses_occurrence_ordinal);
        let source_by_key = index_by_key(source, attribute_name, plan.uses_occurrence_ordinal);
        let winner_by_key = index_by_key(winner, attribute_name, plan.uses_occurrence_ordinal);

        let mut deleted: Vec<&String> = vanilla_by_key
            .keys()
            .filter(|key| !source_by_key.contains_key(*key))
            .collect();
        deleted.sort();
        for key in deleted {
            let keyed_path = keyed_path(parent_path, element_name, plan, key);
            findings.push(if !winner_by_key.contains_key(key.as_str()) {
                covered_finding(
                    source_path,
                    &keyed_path,
                    "The candidate winner preserves the source keyed-subtree deletion.",
                )
            } else {
                not_covered_finding(
                    source_path,
                    &keyed_path,
                    "The candidate winner still contains a keyed subtree deleted by the source.",
                )
            });
        }

        let mut added: Vec<&String> = source_by_key
            .keys()
            .filter(|key| !vanilla_by_key.contains_key(*key))
            .collect();
        added.sort();
        for key in added {
            let keyed_path = keyed_path(parent_path, element_name, plan, key);
            match winner_by_key.get(key.as_str()) {
                None => findings.push(not_covered_finding(
                    source_path,
                    &keyed_path,
                    "The candidate winner is missing a keyed subtree added by the source.",
                )),
                Some(winner_element) => {
                    if semantically_equal(&source_by_key[key.as_str()], winner_element) {
                        findings.push(covered_finding(
                            source_path,
                            &keyed_path,
                            "The candidate winner contains the exact keyed subtree added by the source.",
                        ));
                    } else {
                        findings.push(not_covered_finding(
                            source_path,
                            &keyed_path,
                            "A keyed subtree added by the source exists in the winner but is not an exact semantic match.",
                        ));
                    }
                }
            }
        }

        let mut changed: Vec<&String> = vanilla_by_key
            .keys()
            .filter(|key| source_by_key.contains_key(*key))
            .collect();
        changed.sort();
        for key in changed {
            let vanilla_element = &vanilla_by_key[key.as_str()];
            let source_element = &source_by_key[key.as_str()];

            if semantically_equal(vanilla_element, source_element) {
                continue;
            }

            let keyed_path = keyed_path(parent_path, element_name, plan, key);
            match winner_by_key.get(key.as_str()) {
                None => findings.push(not_covered_finding(
                    source_path,
                    &keyed_path,
                    "The candidate winner is missing a keyed subtree changed by the source.",
                )),
                Some(winner_element) => self.analyze_element(
                    vanilla_element,
                    source_element,
                    winner_element,
                    &keyed_path,
                    source_path,
                    findings,
                ),
            }
        }
    }
}

fn covered_finding(source_path: &str, location: &str, message: &str) -> XmlCoverageFinding {
    XmlCoverageFinding::new(source_path, location, XmlCoverageStatus::Covered, message)
}

fn review_finding(source_path: &str, location: &str, message: &str) -> XmlCoverageFinding {
    XmlCoverageFinding::new(
        source_path,
        location,
        XmlCoverageStatus::ReviewRequired,
        message,
    )
}

fn not_covered_finding(source_path: &str, location: &str, message: &str) -> XmlCoverageFinding {
    XmlCoverageFinding::new(
        source_path,
        location,
        XmlCoverageStatus::NotCovered,
        message,
    )
}

/// `XmlCoverageAnalyzer.AnalyzeAttributes`.
fn analyze_attributes(
    vanilla: &CoverageElement,
    source: &CoverageElement,
    winner: &CoverageElement,
    path: &str,
    source_path: &str,
    findings: &mut Vec<XmlCoverageFinding>,
) {
    let vanilla_attributes = get_attributes(vanilla);
    let source_attributes = get_attributes(source);
    let winner_attributes = get_attributes(winner);

    let mut names: Vec<&String> = vanilla_attributes
        .keys()
        .chain(source_attributes.keys())
        .collect();
    names.sort();
    names.dedup();

    for attribute_name in names {
        let vanilla_value = vanilla_attributes.get(attribute_name).map(String::as_str);
        let source_value = source_attributes.get(attribute_name).map(String::as_str);

        let vanilla_has = vanilla_attributes.contains_key(attribute_name);
        let source_has = source_attributes.contains_key(attribute_name);

        if vanilla_has == source_has && vanilla_value == source_value {
            continue;
        }

        let winner_value = winner_attributes.get(attribute_name).map(String::as_str);
        let winner_has = winner_attributes.contains_key(attribute_name);
        let attribute_path = format!("{0}/@{1}", path, display_name(attribute_name));

        if winner_has == source_has && (!source_has || winner_value == source_value) {
            findings.push(covered_finding(
                source_path,
                &attribute_path,
                if source_has {
                    "The candidate winner contains the source attribute value."
                } else {
                    "The candidate winner preserves the source attribute deletion."
                },
            ));
        } else {
            findings.push(not_covered_finding(
                source_path,
                &attribute_path,
                if source_has {
                    "The candidate winner does not contain the source attribute value."
                } else {
                    "The candidate winner still contains an attribute deleted by the source."
                },
            ));
        }
    }
}

/// `XmlCoverageAnalyzer.AnalyzeDirectText`.
fn analyze_direct_text(
    vanilla: &CoverageElement,
    source: &CoverageElement,
    winner: &CoverageElement,
    path: &str,
    source_path: &str,
    findings: &mut Vec<XmlCoverageFinding>,
) {
    let vanilla_text = get_direct_text(vanilla);
    let source_text = get_direct_text(source);

    if vanilla_text == source_text {
        return;
    }

    if get_direct_text(winner) == source_text {
        findings.push(covered_finding(
            source_path,
            &format!("{0}/text()", path),
            "The candidate winner contains the source text value.",
        ));
    } else {
        findings.push(not_covered_finding(
            source_path,
            &format!("{0}/text()", path),
            "The candidate winner does not contain the source text value.",
        ));
    }
}

/// `XmlCoverageAnalyzer.AnalyzeTopology`: child order can matter; preserve
/// ordering changes made by the source.
fn analyze_topology(
    vanilla: &[&CoverageElement],
    source: &[&CoverageElement],
    winner: &[&CoverageElement],
    plans: &HashMap<String, IdentityPlan>,
    path: &str,
    source_path: &str,
    findings: &mut Vec<XmlCoverageFinding>,
) {
    let vanilla_tokens = try_get_tokens(vanilla, plans, false);
    let source_tokens = try_get_tokens(source, plans, false);
    let winner_tokens = try_get_tokens(winner, plans, true);

    let (Some(vanilla_tokens), Some(source_tokens)) = (vanilla_tokens, source_tokens) else {
        if have_same_name_counts(vanilla, source)
            && !vanilla
                .iter()
                .map(|child| child.name.clone())
                .collect::<Vec<_>>()
                .eq(&source
                    .iter()
                    .map(|child| child.name.clone())
                    .collect::<Vec<_>>())
        {
            findings.push(review_finding(
                source_path,
                path,
                "The source reorders children whose stable identity cannot be proven.",
            ));
        }
        return;
    };

    let common: HashSet<String> = vanilla_tokens
        .iter()
        .filter(|token| source_tokens.contains(token))
        .cloned()
        .collect();

    let vanilla_common: Vec<&String> = vanilla_tokens
        .iter()
        .filter(|token| common.contains(*token))
        .collect();
    let source_common: Vec<&String> = source_tokens
        .iter()
        .filter(|token| common.contains(*token))
        .collect();
    if vanilla_common != source_common {
        findings.push(review_finding(
            source_path,
            path,
            "The source reorders existing children; order semantics require review.",
        ));
        return;
    }

    let has_addition = source_tokens
        .iter()
        .any(|token| !vanilla_tokens.contains(token));

    if !has_addition {
        return;
    }

    let Some(winner_tokens) = winner_tokens else {
        return;
    };

    let source_token_set: HashSet<&String> = source_tokens.iter().collect();
    let winner_projection: Vec<&String> = winner_tokens
        .iter()
        .filter(|token| source_token_set.contains(*token))
        .collect();

    if winner_projection.len() == source_tokens.len()
        && winner_projection != source_tokens.iter().collect::<Vec<_>>()
    {
        findings.push(review_finding(
            source_path,
            path,
            "The winner places a source-added keyed subtree in a different relative order.",
        ));
    }
}

/// `XmlCoverageAnalyzer.SelectIdentityPlan`.
fn select_identity_plan(
    vanilla: &[&CoverageElement],
    source: &[&CoverageElement],
    winner: &[&CoverageElement],
) -> IdentityPlan {
    let documents = [vanilla, source, winner];

    for candidate in STABLE_IDENTITY_ATTRIBUTES {
        let mut valid = true;
        let mut has_duplicates = false;
        let mut total = 0usize;

        for elements in &documents {
            let mut values: Vec<String> = Vec::new();

            for element in elements.iter().copied() {
                match try_get_identity_attribute(element, candidate) {
                    Some(value) => values.push(value.to_owned()),
                    None => {
                        valid = false;
                        break;
                    }
                }
            }

            if !valid {
                break;
            }

            let distinct: HashSet<&String> = values.iter().collect();
            has_duplicates |= values.len() != distinct.len();
            total += values.len();
        }

        if valid && total > 0 {
            if !has_duplicates {
                return IdentityPlan::keyed(candidate, false);
            }

            if can_use_occurrence_ordinal(&documents, candidate) {
                return IdentityPlan::keyed(candidate, true);
            }
        }
    }

    if documents.iter().all(|elements| elements.len() <= 1) {
        return IdentityPlan::singleton();
    }

    IdentityPlan::ambiguous(
        "Sibling elements do not have a unique stable name, id, or key attribute; positional matching is unsafe.",
    )
}

fn try_get_identity_attribute<'a>(
    element: &'a CoverageElement,
    local_name: &str,
) -> Option<&'a str> {
    let matches: Vec<&str> = element
        .attributes_without_declarations()
        .filter(|(name, _)| {
            // C# requires an empty namespace and a case-insensitive local
            // name match.
            !name.contains('{') && local_name_of(name).eq_ignore_ascii_case(local_name)
        })
        .map(|(_, value)| value.as_str())
        .collect();

    if matches.len() == 1 && !matches[0].is_empty() {
        return Some(matches[0]);
    }

    None
}

fn index_by_key<'a>(
    elements: &[&'a CoverageElement],
    attribute_name: &str,
    uses_occurrence_ordinal: bool,
) -> HashMap<String, &'a CoverageElement> {
    let mut result: HashMap<String, &CoverageElement> = HashMap::new();
    let mut occurrences: HashMap<String, usize> = HashMap::new();

    for element in elements {
        let value = get_identity_value(element, attribute_name);
        let mut key = value.clone();

        if uses_occurrence_ordinal {
            let occurrence = occurrences.entry(value.clone()).or_insert(0);
            *occurrence += 1;
            key = format!("{0}{1}{2}", value, OCCURRENCE_SEPARATOR, *occurrence);
        }

        result.insert(key, element);
    }

    result
}

/// `XmlCoverageAnalyzer.CanUseOccurrenceOrdinal`: use occurrence order to
/// distinguish repeated keys only when their counts agree across documents.
fn can_use_occurrence_ordinal(documents: &[&[&CoverageElement]], attribute_name: &str) -> bool {
    let mut duplicated_values: Vec<String> = Vec::new();

    for document in documents {
        let mut seen: HashMap<String, Vec<&CoverageElement>> = HashMap::new();
        for element in document.iter() {
            let value = get_identity_value(element, attribute_name);
            seen.entry(value).or_default().push(*element);
        }
        for (value, group) in seen {
            if group.len() > 1 && !duplicated_values.contains(&value) {
                duplicated_values.push(value);
            }
        }
    }

    for value in &duplicated_values {
        let mut expected_count: Option<usize> = None;

        for document in documents {
            let group: Vec<&CoverageElement> = document
                .iter()
                .copied()
                .filter(|element| get_identity_value(element, attribute_name) == *value)
                .collect();

            let count = group.len();
            match expected_count {
                None => expected_count = Some(count),
                Some(expected) if count != expected => return false,
                _ => {}
            }

            if count < 2 {
                return false;
            }

            if group
                .iter()
                .skip(1)
                .any(|element| !semantically_equal(group[0], element))
            {
                return false;
            }
        }
    }

    !duplicated_values.is_empty()
}

fn get_identity_value(element: &CoverageElement, attribute_name: &str) -> String {
    try_get_identity_attribute(element, attribute_name)
        .expect("A previously validated XML identity attribute is missing.")
        .to_owned()
}

/// `XmlCoverageAnalyzer.TryGetTokens`.
fn try_get_tokens(
    elements: &[&CoverageElement],
    plans: &HashMap<String, IdentityPlan>,
    ignore_unknown_names: bool,
) -> Option<Vec<String>> {
    let mut tokens: Vec<String> = Vec::with_capacity(elements.len());
    let mut occurrences: HashMap<String, usize> = HashMap::new();

    for element in elements {
        let Some(plan) = plans.get(&element.name) else {
            if ignore_unknown_names {
                continue;
            }
            return None;
        };

        if plan.kind == IdentityKind::Ambiguous {
            return None;
        }

        let name = display_name(&element.name);

        if plan.kind == IdentityKind::Keyed {
            let attribute_name = plan.attribute_name.as_deref().expect("keyed plan");
            let identity = get_identity_value(element, attribute_name);
            let mut token = format!("K|{0}|{1}|{2}", name, attribute_name, identity);

            if plan.uses_occurrence_ordinal {
                let occurrence_key = format!("{0}|{1}|{2}", name, attribute_name, identity);
                let occurrence = occurrences.entry(occurrence_key.clone()).or_insert(0);
                *occurrence += 1;
                token += &format!("|#{0}", *occurrence);
            }

            tokens.push(token);
        } else {
            tokens.push(format!("S|{0}", name));
        }
    }

    Some(tokens)
}

/// `XmlCoverageAnalyzer.HaveSameNameCounts`.
fn have_same_name_counts(left: &[&CoverageElement], right: &[&CoverageElement]) -> bool {
    let counts = |elements: &[&CoverageElement]| {
        let mut counts: Vec<(String, usize)> = Vec::new();
        for element in elements {
            match counts.iter_mut().find(|(name, _)| name == &element.name) {
                Some((_, count)) => *count += 1,
                None => counts.push((element.name.clone(), 1)),
            }
        }
        counts.sort();
        counts
    };
    counts(left) == counts(right)
}

/// `XmlCoverageAnalyzer.SemanticallyEqual`.
fn semantically_equal(left: &CoverageElement, right: &CoverageElement) -> bool {
    canonicalize(left, get_inherited_whitespace_preservation(left))
        == canonicalize(right, get_inherited_whitespace_preservation(right))
}

/// `XmlCoverageAnalyzer.SemanticSequenceEqual`.
fn semantic_sequence_equal(left: &[&CoverageElement], right: &[&CoverageElement]) -> bool {
    left.iter()
        .map(|element| canonicalize(element, get_inherited_whitespace_preservation(element)))
        .eq(right
            .iter()
            .map(|element| canonicalize(element, get_inherited_whitespace_preservation(element))))
}

/// `XmlCoverageAnalyzer.AllSemanticallyEqual`.
fn all_semantically_equal(elements: &[&CoverageElement]) -> bool {
    !elements.is_empty()
        && elements[1..]
            .iter()
            .all(|element| semantically_equal(elements[0], element))
}

/// `XmlCoverageAnalyzer.Canonicalize`: include text lengths so adjoining
/// values cannot produce an ambiguous comparison string.
fn canonicalize(element: &CoverageElement, preserve_whitespace: bool) -> String {
    let preserve_here = resolve_whitespace_preservation(element, preserve_whitespace);
    let mut builder = String::new();

    builder.push('E');
    append_length_prefixed(&mut builder, &display_name(&element.name));

    let mut attributes: Vec<(&String, &String)> =
        element.attributes_without_declarations().collect();
    attributes.sort_by(|left, right| left.0.cmp(&right.0));
    for (name, value) in attributes {
        builder.push('A');
        append_length_prefixed(&mut builder, name);
        append_length_prefixed(&mut builder, value);
    }

    builder.push('C');

    let mut text = String::new();

    for child in &element.children {
        match child {
            CoverageNode::Element(child_element) => {
                append_canonical_text(&mut builder, &mut text, preserve_here);
                builder.push_str(&canonicalize(child_element, preserve_here));
            }
            CoverageNode::Text(text_node) => text.push_str(text_node),
        }
    }

    append_canonical_text(&mut builder, &mut text, preserve_here);

    builder.push('Z');
    builder
}

fn append_canonical_text(target: &mut String, text: &mut String, preserve_whitespace: bool) {
    if !text.is_empty() && (preserve_whitespace || !text.trim().is_empty()) {
        target.push('T');
        append_length_prefixed(target, text);
    }
    text.clear();
}

fn append_length_prefixed(target: &mut String, value: &str) {
    target.push_str(&value.len().to_string());
    target.push(':');
    target.push_str(value);
}

/// `XmlCoverageAnalyzer.ResolveWhitespacePreservation`.
fn resolve_whitespace_preservation(element: &CoverageElement, inherited: bool) -> bool {
    match element.attribute(Some(XML_NAMESPACE), "space") {
        None => inherited,
        Some(value) => value == "preserve",
    }
}

/// `XmlCoverageAnalyzer.GetDirectText`.
fn get_direct_text(element: &CoverageElement) -> String {
    let preserve =
        resolve_whitespace_preservation(element, get_inherited_whitespace_preservation(element));

    element
        .text_nodes()
        .iter()
        .filter(|text| preserve || !text.trim().is_empty())
        .map(|text| text.to_string())
        .collect()
}

/// `XmlCoverageAnalyzer.GetInheritedWhitespacePreservation`. The Rust DOM
/// carries no parent links, so the resolver walks the path recorded at parse
/// time through a caller-supplied chain. A standalone element starts from no
/// inherited value.
fn get_inherited_whitespace_preservation(element: &CoverageElement) -> bool {
    element.inherited_space_preserve
}

/// `XmlCoverageAnalyzer.HasMixedContent`.
fn has_mixed_content(element: &CoverageElement) -> bool {
    !element.elements().is_empty() && !get_direct_text(element).is_empty()
}

/// `XmlCoverageAnalyzer.GetAttributes`.
fn get_attributes(element: &CoverageElement) -> HashMap<String, String> {
    element
        .attributes_without_declarations()
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect()
}

/// `XmlCoverageAnalyzer.NormalizeRequiredPath`.
fn normalize_required_path(path: &str) -> Result<String, String> {
    if path.trim().is_empty() {
        return Err("An XML file path is required.".to_owned());
    }

    Ok(PathBuf::from(path)
        .canonicalize()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.to_owned()))
}

/// `XmlCoverageAnalyzer.ExpandedName` / `DisplayName`.
fn display_name(name: &str) -> String {
    name.to_owned()
}

/// `XmlCoverageAnalyzer.KeyedPath`.
fn keyed_path(parent_path: &str, element_name: &str, plan: &IdentityPlan, key: &str) -> String {
    let mut value = key.to_owned();
    let mut ordinal = String::new();

    if plan.uses_occurrence_ordinal {
        if let Some(separator) = key.rfind(OCCURRENCE_SEPARATOR) {
            value = key[..separator].to_owned();
            ordinal = format!("[{0}]", &key[separator + 1..]);
        }
    }

    format!(
        "{0}/{1}[@{2}='{3}']{4}",
        parent_path,
        element_name,
        plan.attribute_name.as_deref().unwrap_or_default(),
        value.replace('\'', "&apos;"),
        ordinal
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn unique_root(tag: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "smr-xml-coverage-{}-{}-{}",
            tag,
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn write_file(root: &Path, name: &str, content: &str) -> String {
        let path = root.join(name);
        std::fs::write(&path, content).unwrap();
        path.to_string_lossy().into_owned()
    }

    fn analyze(vanilla: &str, winner: &str, source: &str) -> XmlCoverageResult {
        let root = unique_root("run");
        let result = XmlCoverageAnalyzer::new(
            DEFAULT_MAX_CHARACTERS_IN_DOCUMENT,
            DEFAULT_MAX_ELEMENT_DEPTH,
        )
        .unwrap()
        .analyze_files(
            &write_file(&root, "vanilla.xml", vanilla),
            &write_file(&root, "winner.xml", winner),
            &[write_file(&root, "source.xml", source)],
        )
        .unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        result
    }

    fn single_finding(result: &XmlCoverageResult) -> (XmlCoverageFinding, XmlCoverageStatus) {
        let findings = result.findings();
        assert_eq!(findings.len(), 1, "expected one finding: {findings:?}");
        let finding = findings[0].clone();
        let status = finding.status;
        (finding, status)
    }

    #[test]
    fn unchanged_source_is_covered() {
        let result = analyze(
            r#"<root><item name="a" value="1"/></root>"#,
            r#"<root><item name="a" value="1"/></root>"#,
            r#"<root><item name="a" value="1"/></root>"#,
        );
        assert_eq!(result.status, XmlCoverageStatus::Covered);
        assert_eq!(
            single_finding(&result).0.message,
            "The source has no semantic changes relative to vanilla."
        );
    }

    #[test]
    fn attribute_change_is_reported_per_value() {
        // The winner reproduces the whole changed group exactly, so the
        // group-level short-circuit reports the exact match.
        let covered = analyze(
            r#"<root><item name="a" value="1"/></root>"#,
            r#"<root><item name="a" value="2"/></root>"#,
            r#"<root><item name="a" value="2"/></root>"#,
        );
        let (finding, _) = single_finding(&covered);
        assert_eq!(finding.status, XmlCoverageStatus::Covered);
        assert_eq!(finding.location, "/root/item");
        assert!(finding.message.contains("exact changed child group"));

        // The winner keeps the vanilla value while the source changed it.
        let not_covered = analyze(
            r#"<root><item name="a" value="1"/></root>"#,
            r#"<root><item name="a" value="3"/></root>"#,
            r#"<root><item name="a" value="2"/></root>"#,
        );
        let (finding, _) = single_finding(&not_covered);
        assert_eq!(finding.status, XmlCoverageStatus::NotCovered);
        assert_eq!(finding.location, "/root/item[@name='a']/@value");
    }

    #[test]
    fn keyed_child_groups_are_matched_by_identity() {
        // The winner keeps the source deletion but adds an unrelated child,
        // so the group is analyzed key by key.
        let deleted = analyze(
            r#"<root><item name="a"/><item name="b"/></root>"#,
            r#"<root><item name="a"/><item name="c"/></root>"#,
            r#"<root><item name="a"/></root>"#,
        );
        let findings = deleted.findings();
        assert!(findings.iter().any(|finding| finding
            .message
            .contains("preserves the source keyed-subtree deletion")));
        assert_eq!(findings.len(), 1);

        let added = analyze(
            r#"<root><item name="a"/></root>"#,
            r#"<root><item name="a"/><item name="b"/></root>"#,
            r#"<root><item name="a"/><item name="b"/></root>"#,
        );
        let (finding, _) = single_finding(&added);
        assert_eq!(finding.status, XmlCoverageStatus::Covered);
        assert!(finding.message.contains("exact changed child group"));

        let missing = analyze(
            r#"<root><item name="a"/></root>"#,
            r#"<root><item name="a"/></root>"#,
            r#"<root><item name="a"/><item name="b"/></root>"#,
        );
        let (finding, _) = single_finding(&missing);
        assert_eq!(finding.status, XmlCoverageStatus::NotCovered);
        assert!(finding
            .message
            .contains("missing a keyed subtree added by the source"));

        let changed = analyze(
            r#"<root><item name="a" value="1"/></root>"#,
            r#"<root><item name="a" value="9"/></root>"#,
            r#"<root><item name="a" value="5"/></root>"#,
        );
        let (finding, _) = single_finding(&changed);
        assert_eq!(finding.status, XmlCoverageStatus::NotCovered);
        assert_eq!(finding.location, "/root/item[@name='a']/@value");
    }

    #[test]
    fn reorder_and_unkeyed_insertion_require_review() {
        let reorder = analyze(
            r#"<root><item name="a"/><item name="b"/></root>"#,
            r#"<root><item name="b"/><item name="a"/></root>"#,
            r#"<root><item name="b"/><item name="a"/></root>"#,
        );
        let findings = reorder.findings();
        assert!(findings
            .iter()
            .any(|finding| finding.message.contains("reorders")));
        assert!(findings
            .iter()
            .any(|finding| finding.status == XmlCoverageStatus::Covered));

        // The winner must differ from the source group for the singleton
        // path to reach the unkeyed-insertion review.
        let insertion = analyze(
            r#"<root><item name="a"/></root>"#,
            r#"<root><item name="a"/><extra x="1"/></root>"#,
            r#"<root><item name="a"/><extra x="2"/></root>"#,
        );
        let (finding, _) = single_finding(&insertion);
        assert_eq!(finding.status, XmlCoverageStatus::ReviewRequired);
        assert!(finding.message.contains("unkeyed element"));
    }

    #[test]
    fn mixed_content_and_processing_instructions_require_review() {
        let mixed = analyze(
            r#"<root>text<item name="a"/></root>"#,
            r#"<root>changed<item name="a"/></root>"#,
            r#"<root>changed<item name="a"/></root>"#,
        );
        let (finding, _) = single_finding(&mixed);
        assert_eq!(finding.status, XmlCoverageStatus::ReviewRequired);

        let instruction = analyze(
            r#"<root><?php echo 1; ?><item name="a"/></root>"#,
            r#"<root><item name="a"/></root>"#,
            r#"<root><item name="a"/></root>"#,
        );
        let (finding, _) = single_finding(&instruction);
        assert_eq!(finding.status, XmlCoverageStatus::ReviewRequired);
        assert!(finding.message.contains("processing instruction"));
    }

    #[test]
    fn text_changes_follow_xml_space_rules() {
        // Whitespace-only text is not a semantic change without preservation.
        let result = analyze(
            "<root><value>  x  </value></root>",
            "<root><value>x</value></root>",
            "<root><value>x</value></root>",
        );
        let (finding, _) = single_finding(&result);
        assert_eq!(finding.status, XmlCoverageStatus::Covered);

        // Inside xml:space="preserve" the whitespace text is significant, so
        // the vanilla/source difference is a change the winner drops.
        let preserved = analyze(
            "<root xml:space=\"preserve\"><value>  x  </value></root>",
            "<root xml:space=\"preserve\"><value>x</value></root>",
            "<root xml:space=\"preserve\"><value>  x  </value></root>",
        );
        let (finding, _) = single_finding(&preserved);
        assert_eq!(finding.status, XmlCoverageStatus::Covered);
        assert!(finding.message.contains("no semantic changes"));
    }

    #[test]
    fn missing_or_unreadable_documents_are_reviewed() {
        let root = unique_root("missing");
        let vanilla = write_file(&root, "vanilla.xml", "<root/>");
        let winner = write_file(&root, "winner.xml", "<root/>");
        let result = XmlCoverageAnalyzer::new(
            DEFAULT_MAX_CHARACTERS_IN_DOCUMENT,
            DEFAULT_MAX_ELEMENT_DEPTH,
        )
        .unwrap()
        .analyze_files(
            &vanilla,
            &winner,
            &[root.join("nope.xml").to_string_lossy().into_owned()],
        )
        .unwrap();
        assert_eq!(result.status, XmlCoverageStatus::ReviewRequired);
        assert!(result.findings()[0]
            .message
            .contains("Source XML could not be analyzed securely"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn depth_limit_rejects_deep_documents() {
        let root = unique_root("depth");
        let mut deep = String::from("<r>");
        for _ in 0..300 {
            deep.push_str("<a>");
        }
        for _ in 0..300 {
            deep.push_str("</a>");
        }
        deep.push_str("</r>");
        let vanilla = write_file(&root, "vanilla.xml", "<r/>");
        let winner = write_file(&root, "winner.xml", "<r/>");
        let source = write_file(&root, "source.xml", &deep);
        let result = XmlCoverageAnalyzer::new(DEFAULT_MAX_CHARACTERS_IN_DOCUMENT, 256)
            .unwrap()
            .analyze_files(&vanilla, &winner, &[source])
            .unwrap();
        assert_eq!(result.status, XmlCoverageStatus::ReviewRequired);
        assert!(result.findings()[0]
            .message
            .contains("exceeds the configured limit"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn repeated_stackable_attributes_are_retained_like_the_game() {
        let retained = retain_first_stackable(
            r#"<redxml><definitions><items><item name="a" stackable="true" stackable="false"/></items></definitions></redxml>"#,
        )
        .unwrap();
        assert!(retained.contains(r#"stackable="true""#));
        assert!(!retained.contains(r#"stackable="false""#));

        // Outside the item path repeated attributes are not touched.
        assert!(retain_first_stackable(
            r#"<root><item name="a" stackable="true" stackable="false"/></root>"#
        )
        .is_none());
    }

    #[test]
    fn occurrence_ordinals_distinguish_identical_repeated_keys() {
        // Three identical keyed children where the source deletes one: the
        // occurrence-ordinal plan can match them positionally by value.
        let result = analyze(
            r#"<root><item name="x"/><item name="x"/><item name="x"/></root>"#,
            r#"<root><item name="x"/><item name="x"/></root>"#,
            r#"<root><item name="x"/><item name="x"/></root>"#,
        );
        assert_eq!(result.status, XmlCoverageStatus::Covered);
    }
}
