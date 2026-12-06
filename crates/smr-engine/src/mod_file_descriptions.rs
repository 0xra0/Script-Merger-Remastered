//! Semantic conflict descriptions for indexed ModFile entries.
//!
//! This ports the non-XML branches of `ModFile.GetSemanticConflictDescription`.
//! XML override descriptions remain supplied by the separate XML tooltip
//! analyzer, which is not yet ported.

use crate::mod_file_categories::CategoryId;
use crate::mod_file_conflict_analysis::{ModFileConflictAnalysis, ModFileConflictInput};
use std::fmt;

const NEWLINE: &str = if cfg!(windows) { "\r\n" } else { "\n" };

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModFileDescriptionError {
    MissingXmlOverrideDescription,
}

impl fmt::Display for ModFileDescriptionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingXmlOverrideDescription => {
                f.write_str("XML override descriptions must be supplied by the XML tooltip analyzer.")
            }
        }
    }
}

impl std::error::Error for ModFileDescriptionError {}

/// Build the C# fallback description for a file conflict.
///
/// `xml_override_description` must be provided for XML-definition override
/// entries; it is produced by the separate XML override tooltip analyzer and
/// is deliberately not guessed here. Custom category instances are not part
/// of the current `CategoryId` projection.
pub fn semantic_conflict_description(
    input: &ModFileConflictInput,
    analysis: &ModFileConflictAnalysis,
    xml_override_description: Option<&str>,
) -> Result<String, ModFileDescriptionError> {
    if input.category == CategoryId::PrecompiledScript {
        if starts_with_ignore_ascii_case(&input.relative_path, "Enums\\") {
            return Ok("These mods use the same number for different options. One mod can mistake another mod's option for its own. Changing priority cannot fix this. See Diagnostics for the affected mods.".to_owned());
        }

        if analysis.is_scoped_member {
            return Ok("These mods give the same script field different definitions or starting values. See Diagnostics for merge options.".to_owned());
        }

        if analysis.has_wrapper_conflict {
            return Ok("Some changes to this function do not run.\nSee Diagnostics for the affected mods and available solutions.".replace("\n", NEWLINE));
        }

        if analysis.has_precompiled_priority_conflict && analysis.has_blob_loose_conflict {
            return Ok(format!(
                "Multiple compiled scripts (.rsblob) and a loose script (.ws) provide this definition.{NEWLINE}Load order selects a compiled version, which overrides the loose-script changes. See Diagnostics for guidance."
            ));
        }

        if analysis.has_precompiled_priority_conflict {
            return Ok(format!(
                "Multiple compiled scripts (.rsblob) provide this definition.{NEWLINE}Load order selects one version. See Diagnostics for guidance."
            ));
        }

        if analysis.has_blob_loose_conflict {
            if starts_with_ignore_ascii_case(&input.relative_path, "Functions\\") {
                return Ok(format!(
                    "The compiled script overrides these loose-script changes.{NEWLINE}Changing priority or merging loose scripts alone will not restore them. See Diagnostics for merge options."
                ));
            }
            return Ok(format!(
                "The compiled definition overrides the loose definition.{NEWLINE}Changing priority or merging loose scripts alone will not restore it. See Diagnostics for merge options."
            ));
        }

        // The semantic-analysis build intentionally returns an empty fallback
        // when no specific semantic conflict applies.
        return Ok(String::new());
    }

    if input.category == CategoryId::XmlDefinitionOverride {
        return xml_override_description
            .map(str::to_owned)
            .ok_or(ModFileDescriptionError::MissingXmlOverrideDescription);
    }

    let description = match input.category {
        CategoryId::Script => format!(
            "These mods provide different versions of the same script file.{NEWLINE}Merge the versions to combine their changes."
        ),
        CategoryId::Xml => format!(
            "These mods provide different versions of the same XML file.{NEWLINE}Merge the versions to combine their changes."
        ),
        CategoryId::BundleText => format!(
            "These mods provide different versions of the same bundled text file.{NEWLINE}Merge the versions to combine their changes."
        ),
        CategoryId::DlcBundleResource => format!(
            "These DLCs supply the same resource.{NEWLINE}DLC load order selects the active version; the resource cannot be merged."
        ),
        CategoryId::BundleNotMergeable => format!(
            "These mods supply the same non-text resource.{NEWLINE}Load order selects the active version; the resource cannot be merged."
        ),
        CategoryId::FlatNotMergeable => format!(
            "These mods supply the same loose file.{NEWLINE}Script Merger does not support merging this file type."
        ),
        CategoryId::PrecompiledScript | CategoryId::XmlDefinitionOverride => unreachable!(),
    };

    Ok(description)
}

fn starts_with_ignore_ascii_case(value: &str, prefix: &str) -> bool {
    value
        .get(..prefix.len())
        .is_some_and(|candidate| candidate.eq_ignore_ascii_case(prefix))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mod_file_conflict_analysis::ModFileConflictSource;

    fn input(path: &str, category: CategoryId) -> ModFileConflictInput {
        ModFileConflictInput {
            relative_path: path.to_owned(),
            category,
            mods: vec![ModFileConflictSource::new("modA")],
            load_order: None,
            load_order_valid: None,
            xml_override_policy_suppresses_conflict: false,
            xml_has_no_active_variant_pair: false,
        }
    }

    fn analysis() -> ModFileConflictAnalysis {
        ModFileConflictAnalysis::default()
    }

    #[test]
    fn enum_description_is_priority_independent() {
        let text = semantic_conflict_description(
            &input("Enums\\EArmorStyle", CategoryId::PrecompiledScript),
            &analysis(),
            None,
        )
        .unwrap();
        assert!(text.contains("Changing priority cannot fix this."));
    }

    #[test]
    fn scoped_member_description_uses_field_and_starting_value_wording() {
        let mut result = analysis();
        result.is_scoped_member = true;
        let text = semantic_conflict_description(
            &input("Defaults\\CActor\\health", CategoryId::PrecompiledScript),
            &result,
            None,
        )
        .unwrap();
        assert!(text.contains("different definitions or starting values"));
    }

    #[test]
    fn wrapper_description_has_precedence_over_other_precompiled_descriptions() {
        let mut result = analysis();
        result.has_wrapper_conflict = true;
        result.has_precompiled_priority_conflict = true;
        let text = semantic_conflict_description(
            &input("Functions\\Global\\Run", CategoryId::PrecompiledScript),
            &result,
            None,
        )
        .unwrap();
        assert!(text.starts_with("Some changes to this function do not run."));
    }

    #[test]
    fn compiled_and_loose_overlap_description_is_distinct() {
        let mut result = analysis();
        result.has_precompiled_priority_conflict = true;
        result.has_blob_loose_conflict = true;
        let text = semantic_conflict_description(
            &input("Types\\CActor", CategoryId::PrecompiledScript),
            &result,
            None,
        )
        .unwrap();
        assert!(text.contains("Multiple compiled scripts (.rsblob) and a loose script (.ws)"));
    }

    #[test]
    fn function_overlap_uses_function_specific_loose_script_text() {
        let mut result = analysis();
        result.has_blob_loose_conflict = true;
        let text = semantic_conflict_description(
            &input("Functions\\Global\\Run", CategoryId::PrecompiledScript),
            &result,
            None,
        )
        .unwrap();
        assert!(text.contains("overrides these loose-script changes"));
    }

    #[test]
    fn ordinary_category_descriptions_match_csharp_fallbacks() {
        let cases = [
            (CategoryId::Script, "same script file"),
            (CategoryId::Xml, "same XML file"),
            (CategoryId::BundleText, "same bundled text file"),
            (CategoryId::DlcBundleResource, "DLC load order"),
            (CategoryId::BundleNotMergeable, "non-text resource"),
            (CategoryId::FlatNotMergeable, "same loose file"),
        ];
        for (category, expected) in cases {
            let text = semantic_conflict_description(
                &input("resource", category),
                &analysis(),
                None,
            )
            .unwrap();
            assert!(text.contains(expected), "{category:?}: {text}");
        }
    }

    #[test]
    fn xml_override_requires_the_xml_tooltip_result() {
        let error = semantic_conflict_description(
            &input("xml\\item.xml", CategoryId::XmlDefinitionOverride),
            &analysis(),
            None,
        )
        .unwrap_err();
        assert_eq!(error, ModFileDescriptionError::MissingXmlOverrideDescription);
    }

    #[test]
    fn xml_override_uses_the_caller_supplied_tooltip_verbatim() {
        let text = semantic_conflict_description(
            &input("xml\\item.xml", CategoryId::XmlDefinitionOverride),
            &analysis(),
            Some("Resolved XML override explanation"),
        )
        .unwrap();
        assert_eq!(text, "Resolved XML override explanation");
    }
}
