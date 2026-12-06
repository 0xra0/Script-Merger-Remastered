//! File-index category metadata and localization fallbacks.
//!
//! This is the Rust counterpart of `FileIndex/ModFileCategory.cs` and
//! `FileIndex/Categories.cs`. The engine stores the English fallback and
//! resource context; callers can resolve localized text at access time.

use std::borrow::Cow;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CategoryId {
    Script,
    Xml,
    BundleText,
    PrecompiledScript,
    XmlDefinitionOverride,
    DlcBundleResource,
    BundleNotMergeable,
    FlatNotMergeable,
}

impl CategoryId {
    pub const ALL: [Self; 8] = [
        Self::Script,
        Self::Xml,
        Self::BundleText,
        Self::PrecompiledScript,
        Self::XmlDefinitionOverride,
        Self::DlcBundleResource,
        Self::BundleNotMergeable,
        Self::FlatNotMergeable,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Script => "Script",
            Self::Xml => "Xml",
            Self::BundleText => "BundleText",
            Self::PrecompiledScript => "PrecompiledScript",
            Self::XmlDefinitionOverride => "XmlDefinitionOverride",
            Self::DlcBundleResource => "DlcBundleResource",
            Self::BundleNotMergeable => "BundleNotMergeable",
            Self::FlatNotMergeable => "FlatNotMergeable",
        }
    }
}

/// Metadata for one file-index category.
///
/// `display_name_with` and `tool_tip_text_with` accept the same context/fallback
/// inputs used by the C# `UiText.T` delegates. Custom categories created with
/// `new` retain their supplied strings without localization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModFileCategory {
    order_index: i32,
    display_name: Cow<'static, str>,
    tool_tip_text: Cow<'static, str>,
    is_supported: bool,
    is_bundled: bool,
    localized: bool,
}

impl ModFileCategory {
    pub fn new(
        order_index: i32,
        display_name: impl Into<String>,
        tool_tip_text: impl Into<String>,
        is_supported: bool,
        is_bundled: bool,
    ) -> Self {
        Self {
            order_index,
            display_name: Cow::Owned(display_name.into()),
            tool_tip_text: Cow::Owned(tool_tip_text.into()),
            is_supported,
            is_bundled,
            localized: false,
        }
    }

    const fn localized(
        order_index: i32,
        display_name: &'static str,
        tool_tip_text: &'static str,
        is_supported: bool,
        is_bundled: bool,
    ) -> Self {
        Self {
            order_index,
            display_name: Cow::Borrowed(display_name),
            tool_tip_text: Cow::Borrowed(tool_tip_text),
            is_supported,
            is_bundled,
            localized: true,
        }
    }

    pub const fn order_index(&self) -> i32 {
        self.order_index
    }

    pub const fn is_supported(&self) -> bool {
        self.is_supported
    }

    pub const fn is_bundled(&self) -> bool {
        self.is_bundled
    }

    pub fn display_name(&self) -> &str {
        self.display_name.as_ref()
    }

    pub fn tool_tip_text(&self) -> &str {
        self.tool_tip_text.as_ref()
    }

    pub fn display_name_with(&self, translate: impl Fn(&str, &str) -> String) -> String {
        if self.localized {
            translate("Categories", self.display_name())
        } else {
            self.display_name().to_owned()
        }
    }

    pub fn tool_tip_text_with(&self, translate: impl Fn(&str, &str) -> String) -> String {
        if self.localized {
            translate("Categories", self.tool_tip_text())
        } else {
            self.tool_tip_text().to_owned()
        }
    }
}

impl fmt::Display for ModFileCategory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}

pub static SCRIPT: ModFileCategory = ModFileCategory::localized(
    1,
    "Scripts",
    "These plaintext .ws files can be merged",
    true,
    false,
);

pub static XML: ModFileCategory = ModFileCategory::localized(
    2,
    "Non-Bundled XML",
    "These .xml text files can be merged",
    true,
    false,
);

pub static BUNDLE_TEXT: ModFileCategory = ModFileCategory::localized(
    3,
    "Bundled Text",
    "These bundled text files can be merged",
    true,
    true,
);

/// The semantic-analysis build of `Categories.PrecompiledScript`.
pub static PRECOMPILED_SCRIPT: ModFileCategory = ModFileCategory::localized(
    5,
    "Precompiled Script Symbols",
    concat!(
        "Overlapping compiled definitions. Select conventional conflicts and use Create Selected Merges to merge them. ",
        "Mod.io remains read-only.",
    ),
    false,
    false,
);

pub static XML_DEFINITION_OVERRIDE: ModFileCategory = ModFileCategory::localized(
    6,
    "XML Definition Overrides - Not Mergeable",
    concat!(
        "Overlapping XML definition changes. The declared override policy controls field extension ",
        "or whole-definition replacement.",
    ),
    false,
    true,
);

pub static DLC_BUNDLE_RESOURCE: ModFileCategory = ModFileCategory::localized(
    7,
    "DLC Bundle Resources - Not Mergeable",
    "Multiple DLCs supply this resource. DLC load order selects the active version.",
    false,
    true,
);

pub static BUNDLE_NOT_MERGEABLE: ModFileCategory = ModFileCategory::localized(
    8,
    "Bundled Non-text - Not Mergeable",
    "Right-click mods to define your load order instead of merging",
    false,
    true,
);

pub static FLAT_NOT_MERGEABLE: ModFileCategory = ModFileCategory::localized(
    9,
    "Not Mergeable",
    "Script Merger Remastered doesn't know what these files are",
    false,
    false,
);

pub fn category(id: CategoryId) -> &'static ModFileCategory {
    match id {
        CategoryId::Script => &SCRIPT,
        CategoryId::Xml => &XML,
        CategoryId::BundleText => &BUNDLE_TEXT,
        CategoryId::PrecompiledScript => &PRECOMPILED_SCRIPT,
        CategoryId::XmlDefinitionOverride => &XML_DEFINITION_OVERRIDE,
        CategoryId::DlcBundleResource => &DLC_BUNDLE_RESOURCE,
        CategoryId::BundleNotMergeable => &BUNDLE_NOT_MERGEABLE,
        CategoryId::FlatNotMergeable => &FLAT_NOT_MERGEABLE,
    }
}

pub fn all_categories() -> [&'static ModFileCategory; 8] {
    [
        &SCRIPT,
        &XML,
        &BUNDLE_TEXT,
        &PRECOMPILED_SCRIPT,
        &XML_DEFINITION_OVERRIDE,
        &DLC_BUNDLE_RESOURCE,
        &BUNDLE_NOT_MERGEABLE,
        &FLAT_NOT_MERGEABLE,
    ]
}

/// Match the C# `ReferenceEquals` checks, not merely equal category values.
pub fn uses_dlc_runtime_order(category: &ModFileCategory) -> bool {
    std::ptr::eq(category, &XML_DEFINITION_OVERRIDE) || std::ptr::eq(category, &DLC_BUNDLE_RESOURCE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn category_order_matches_the_csharp_index() {
        let order: Vec<i32> = all_categories()
            .iter()
            .map(|category| category.order_index())
            .collect();
        assert_eq!(order, vec![1, 2, 3, 5, 6, 7, 8, 9]);
    }

    #[test]
    fn supported_and_bundled_flags_match_each_category() {
        let flags: Vec<(bool, bool)> = all_categories()
            .iter()
            .map(|category| (category.is_supported(), category.is_bundled()))
            .collect();
        assert_eq!(
            flags,
            vec![
                (true, false),
                (true, false),
                (true, true),
                (false, false),
                (false, true),
                (false, true),
                (false, true),
                (false, false),
            ]
        );
    }

    #[test]
    fn precompiled_category_uses_semantic_analysis_label_and_tooltip() {
        let category = category(CategoryId::PrecompiledScript);
        assert_eq!(category.display_name(), "Precompiled Script Symbols");
        assert!(category
            .tool_tip_text()
            .contains("Mod.io remains read-only."));
        assert!(!category.is_supported());
        assert!(!category.is_bundled());
    }

    #[test]
    fn dlc_runtime_order_applies_only_to_the_two_reference_categories() {
        assert!(uses_dlc_runtime_order(category(
            CategoryId::XmlDefinitionOverride
        )));
        assert!(uses_dlc_runtime_order(category(
            CategoryId::DlcBundleResource
        )));
        assert!(!uses_dlc_runtime_order(category(
            CategoryId::PrecompiledScript
        )));
        assert!(!uses_dlc_runtime_order(category(CategoryId::BundleText)));
    }

    #[test]
    fn category_identity_is_not_replaced_by_value_equality() {
        let cloned = category(CategoryId::XmlDefinitionOverride).clone();
        assert_eq!(&cloned, category(CategoryId::XmlDefinitionOverride));
        assert!(!uses_dlc_runtime_order(&cloned));
    }

    #[test]
    fn localization_callback_receives_the_categories_context_and_fallback() {
        let category = category(CategoryId::Script);
        assert_eq!(
            category.display_name_with(|context, fallback| format!("{context}:{fallback}")),
            "Categories:Scripts"
        );
        assert_eq!(
            category.tool_tip_text_with(|context, fallback| format!("{context}:{fallback}")),
            "Categories:These plaintext .ws files can be merged"
        );
    }

    #[test]
    fn custom_categories_keep_their_supplied_strings_without_localization() {
        let custom = ModFileCategory::new(42, "Custom", "Custom tooltip", true, false);
        assert_eq!(
            custom.display_name_with(|_, _| "translated".to_owned()),
            "Custom"
        );
        assert_eq!(
            custom.tool_tip_text_with(|_, _| "translated".to_owned()),
            "Custom tooltip"
        );
        assert_eq!(custom.to_string(), "Custom");
    }

    #[test]
    fn category_ids_resolve_to_their_named_static_instances() {
        for id in CategoryId::ALL {
            let resolved = category(id);
            assert_eq!(resolved.order_index(), category(id).order_index());
        }
    }
}
