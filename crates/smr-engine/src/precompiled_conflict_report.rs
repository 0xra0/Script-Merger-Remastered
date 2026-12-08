//! Human-readable diagnostics for compiled script conflicts.
//!
//! This is the UI-independent counterpart of
//! `FileIndex/PrecompiledConflictReport.cs`. Conflict decisions are supplied by
//! `mod_file_conflict_analysis`; merge readiness and localized merge guidance
//! are supplied by the caller because the live scanner/UI orchestration is
//! not yet ported.

use crate::mod_file_categories::CategoryId;
use crate::mod_file_conflict_analysis::{ModFileConflictAnalysis, ModFileConflictInput};
use crate::precompiled_conflict_analysis::{is_mod_io_source, PrecompiledConflictSource};

const NEWLINE: &str = if cfg!(windows) { "\r\n" } else { "\n" };
const PARAGRAPH_BREAK: &str = if cfg!(windows) { "\r\n\r\n" } else { "\n\n" };

/// One visible indexed file plus the conflict analysis and merge-preflight
/// facts needed to reproduce `PrecompiledConflictReport`.
///
/// `merge_guidance` and `unavailable_guidance` are caller-resolved strings.
/// This keeps the report formatter independent of the live scanner and UI
/// localization service while allowing the application to supply its existing
/// `BlobMergePreflight.Guidance` output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrecompiledConflictReportFile {
    pub input: ModFileConflictInput,
    pub analysis: ModFileConflictAnalysis,
    pub merge_available: bool,
    pub merge_guidance: Option<String>,
    /// Equivalent to `BlobMergeReadiness.BlockingEnum` when preflight exists.
    pub blocking_enum: Option<String>,
    /// Equivalent to `BlobMergePreflight.Guidance(file)` when merge is
    /// unavailable and a preflight result exists.
    pub unavailable_guidance: Option<String>,
}

impl PrecompiledConflictReportFile {
    pub fn new(input: ModFileConflictInput, analysis: ModFileConflictAnalysis) -> Self {
        Self {
            input,
            analysis,
            merge_available: false,
            merge_guidance: None,
            blocking_enum: None,
            unavailable_guidance: None,
        }
    }

    pub fn with_merge_guidance(mut self, guidance: impl Into<String>) -> Self {
        self.merge_available = true;
        self.merge_guidance = Some(guidance.into());
        self
    }

    pub fn with_unavailable_guidance(mut self, guidance: impl Into<String>) -> Self {
        self.unavailable_guidance = Some(guidance.into());
        self
    }

    pub fn with_blocking_enum(mut self, enumeration: impl Into<String>) -> Self {
        self.blocking_enum = Some(enumeration.into());
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct BlockedGroupKey {
    name: String,
    merge_available: bool,
    unavailable: String,
}

#[derive(Debug, Clone)]
struct BlockedGroup {
    key: BlockedGroupKey,
    files: Vec<usize>,
}

/// Whether a precompiled file should contribute a section to the diagnostics
/// report, matching `PrecompiledConflictReport.HasReport`.
pub fn has_precompiled_conflict_report(file: &PrecompiledConflictReportFile) -> bool {
    if file.input.category != CategoryId::PrecompiledScript || file.input.mods.len() < 2 {
        return false;
    }

    if file.analysis.is_scoped_member {
        return file.analysis.scoped_member_conflict;
    }

    !file.analysis.bypassed_loose_sources.is_empty()
        || !file.analysis.blocked_blob_wrappers.is_empty()
        || file
            .analysis
            .enabled_sources
            .iter()
            .filter(|index| {
                file.input
                    .mods
                    .get(**index)
                    .is_some_and(|source| source.has_precompiled_priority_conflict_definition())
            })
            .count()
            > 1
}

/// Format the reports in the same phases as C# `PrecompiledConflictReport.Format`:
/// scoped members, grouped blocked wrappers/bypassed loose sources, then
/// competing compiled definitions.
pub fn format_precompiled_conflict_reports(files: &[PrecompiledConflictReportFile]) -> Vec<String> {
    let mut reports = Vec::new();

    for file in files
        .iter()
        .filter(|file| file.analysis.is_scoped_member && file.analysis.has_conflict)
    {
        reports.push(scoped_member_report(file, files));
    }

    let symbols: Vec<usize> = files
        .iter()
        .enumerate()
        .filter_map(|(index, file)| {
            (file.input.category == CategoryId::PrecompiledScript
                && file.input.mods.len() > 1
                && !file.analysis.is_scoped_member)
                .then_some(index)
        })
        .collect();

    for group in blocked_groups(&symbols, files) {
        reports.push(blocked_group_report(&group, files));
    }

    let mut ordered_symbols = symbols;
    ordered_symbols.sort_by(|left, right| {
        ordinal_ignore_case_cmp(
            &files[*left].input.relative_path,
            &files[*right].input.relative_path,
        )
    });

    for index in ordered_symbols {
        let file = &files[index];
        let definitions = enabled_priority_definitions(file);
        if definitions.len() >= 2 {
            reports.push(competing_versions_report(file, &definitions, files));
        }
    }

    reports
}

fn blocked_groups(symbols: &[usize], files: &[PrecompiledConflictReportFile]) -> Vec<BlockedGroup> {
    let mut groups: Vec<BlockedGroup> = Vec::new();

    for index in symbols.iter().copied() {
        let file = &files[index];
        if file.analysis.bypassed_loose_sources.is_empty()
            && file.analysis.blocked_blob_wrappers.is_empty()
        {
            continue;
        }

        let key = BlockedGroupKey {
            name: body_name(file).to_uppercase(),
            merge_available: file.merge_available,
            unavailable: unavailable_guidance(file, files),
        };

        if let Some(group) = groups.iter_mut().find(|group| group.key == key) {
            group.files.push(index);
        } else {
            groups.push(BlockedGroup {
                key,
                files: vec![index],
            });
        }
    }

    groups.sort_by(|left, right| game_alphabetical_cmp(&left.key.name, &right.key.name));
    groups
}

fn blocked_group_report(group: &BlockedGroup, files: &[PrecompiledConflictReportFile]) -> String {
    let compiled: Vec<usize> = group
        .files
        .iter()
        .copied()
        .filter(|index| !files[*index].analysis.blocked_blob_wrappers.is_empty())
        .collect();
    let loose: Vec<usize> = group
        .files
        .iter()
        .copied()
        .filter(|index| !files[*index].analysis.bypassed_loose_sources.is_empty())
        .collect();
    let first = &files[group.files[0]];
    let body = body_name(first);
    let mixed = !compiled.is_empty() && !loose.is_empty();
    let mut sections = vec![crate::ui_text::format_text(
        "PrecompiledConflicts",
        "Compiled script conflict — {0}",
        std::slice::from_ref(&body),
    )];

    if group.key.merge_available && mixed {
        sections.push(first.merge_guidance.clone().unwrap_or_default());
    } else if !group.key.merge_available && !group.key.unavailable.is_empty() {
        sections.push(group.key.unavailable.clone());
    }

    if !compiled.is_empty() {
        add_compiled_sections(
            &mut sections,
            &compiled,
            &body,
            group.key.merge_available,
            mixed,
            first,
            files,
        );
    }

    if !loose.is_empty() {
        sections.push(loose_section(
            &loose,
            &body,
            group.key.merge_available,
            mixed,
            first,
            files,
        ));
    }

    sections.join(PARAGRAPH_BREAK)
}

fn add_compiled_sections(
    sections: &mut Vec<String>,
    compiled: &[usize],
    body: &str,
    merge_available: bool,
    mixed: bool,
    first: &PrecompiledConflictReportFile,
    files: &[PrecompiledConflictReportFile],
) {
    // Priority can restore a wrapper only when it and the implementation
    // belong to the same runtime group (Mod.io or conventional).
    let mod_io_body = compiled.iter().any(|index| {
        files[*index]
            .analysis
            .winning_body
            .is_some_and(|source| is_mod_io(&files[*index], source))
    });
    let movable = blocked_wrappers(
        compiled,
        |file, source| is_mod_io(file, source) == mod_io_body,
        files,
    );
    let fixed = blocked_wrappers(
        compiled,
        |file, source| is_mod_io(file, source) != mod_io_body,
        files,
    );

    if !movable.is_empty() {
        let remedy = movable_remedy(
            &movable,
            mod_io_body,
            body,
            merge_available,
            mixed,
            first,
            files,
        );
        sections.push(format!(
            "{}{NEWLINE}{}{PARAGRAPH_BREAK}{}",
            crate::ui_text::format_text(
                "PrecompiledConflicts",
                "{0} prevents the following mods' compiled additions from running:",
                &[body.to_owned()],
            ),
            function_list(&movable, files),
            remedy,
        ));
    }

    if !fixed.is_empty() {
        sections.push(format!(
            "{}{NEWLINE}{}{PARAGRAPH_BREAK}{}",
            crate::ui_text::format_text(
                "PrecompiledConflicts",
                "The mod.io implementation from {0} skips these conventional mods' compiled additions:",
                &[body.to_owned()],
            ),
            function_list(&fixed, files),
            crate::ui_text::format_text(
                "PrecompiledConflicts",
                "Use a conventional installation of {0} to put these additions ahead of it.",
                &[body.to_owned()],
            ),
        ));
    }
}

fn blocked_wrappers<F>(
    compiled: &[usize],
    mut include: F,
    files: &[PrecompiledConflictReportFile],
) -> Vec<(usize, Vec<usize>)>
where
    F: FnMut(&PrecompiledConflictReportFile, usize) -> bool,
{
    compiled
        .iter()
        .copied()
        .filter_map(|file_index| {
            let file = &files[file_index];
            let sources: Vec<usize> = file
                .analysis
                .blocked_blob_wrappers
                .iter()
                .copied()
                .filter(|source| include(file, *source))
                .collect();
            (!sources.is_empty()).then_some((file_index, sources))
        })
        .collect()
}

fn movable_remedy(
    movable: &[(usize, Vec<usize>)],
    mod_io_body: bool,
    body: &str,
    merge_available: bool,
    mixed: bool,
    first: &PrecompiledConflictReportFile,
    files: &[PrecompiledConflictReportFile],
) -> String {
    let remedy = if merge_available {
        let mut source_names = Vec::new();
        for (file_index, sources) in movable {
            for source in sources {
                if let Some(value) = files[*file_index].input.mods.get(*source) {
                    source_names.push(value.name.as_str());
                }
            }
        }
        let names = ordered_names(source_names);
        crate::ui_text::format_text(
            "PrecompiledConflicts",
            "Alternatively, restore only the compiled additions from {0} by giving those mods higher priority than {1}: smaller Priority numbers, or earlier alphabetical folder names when neither has an assigned priority.",
            &[names.join(", "), body.to_owned()],
        )
    } else if mod_io_body {
        crate::ui_text::format_text(
            "PrecompiledConflicts",
            "To include these additions, move the listed mods ahead of {0} in the mod.io load order (smaller priority numbers).",
            &[body.to_owned()],
        )
    } else {
        crate::ui_text::format_text(
            "PrecompiledConflicts",
            "To include these additions, give the listed mods higher priority than {0}: smaller Priority numbers, or folder names that sort earlier alphabetically when neither has an assigned priority.",
            &[body.to_owned()],
        )
    };

    let mut result = remedy;
    if mixed {
        result.push_str(&format!(
            " {}",
            crate::ui_text::t(
                "PrecompiledConflicts",
                "This priority change does not restore loose-script changes."
            )
        ));
    }
    if merge_available && !mixed {
        result = prepend_guidance(first.merge_guidance.as_deref(), &result);
    }
    result
}

fn loose_section(
    loose: &[usize],
    body: &str,
    merge_available: bool,
    mixed: bool,
    first: &PrecompiledConflictReportFile,
    files: &[PrecompiledConflictReportFile],
) -> String {
    let mut remedy = crate::ui_text::t(
        "PrecompiledConflicts",
        "Changing priority cannot restore these loose-script changes.",
    );
    if !merge_available
        && loose.iter().any(|index| {
            files[*index]
                .analysis
                .body_sources
                .iter()
                .any(|source| is_mod_io(&files[*index], *source))
        })
    {
        remedy.push_str(&format!(
            " {}",
            crate::ui_text::t(
                "PrecompiledConflicts",
                "Use a compatible mod.io version, or switch to conventional copies before combining these changes."
            )
        ));
    }
    if merge_available && !mixed {
        remedy = prepend_guidance(first.merge_guidance.as_deref(), &remedy);
    }

    format!(
        "{}{NEWLINE}{}{PARAGRAPH_BREAK}{}",
        crate::ui_text::format_text(
            "PrecompiledConflicts",
            "{0}'s compiled version prevents these loose-script changes from running:",
            &[body.to_owned()],
        ),
        function_list(
            &loose
                .iter()
                .copied()
                .map(|index| (index, files[index].analysis.bypassed_loose_sources.clone()))
                .collect::<Vec<_>>(),
            files
        ),
        remedy
    )
}

fn competing_versions_report(
    file: &PrecompiledConflictReportFile,
    definitions: &[usize],
    visible: &[PrecompiledConflictReportFile],
) -> String {
    let has_mod_io = definitions.iter().any(|source| is_mod_io(file, *source));
    let has_conventional = definitions.iter().any(|source| !is_mod_io(file, *source));

    let mut guidance = if has_mod_io && has_conventional {
        crate::ui_text::t(
            "PrecompiledConflicts",
            "An enabled mod.io version has priority over conventional versions. To select a conventional version, disable the competing mod.io versions. Combining the versions requires a compatibility patch.",
        )
    } else if has_mod_io {
        crate::ui_text::t(
            "PrecompiledConflicts",
            "Priority selects one version. Move your preferred mod ahead of the others in the mod.io load order (a smaller priority number). Combining the versions requires a compatibility patch.",
        )
    } else {
        crate::ui_text::t(
            "PrecompiledConflicts",
            "Priority selects one version. Give your preferred mod higher priority: a smaller Priority number, or an earlier alphabetical folder name when neither has an assigned priority.",
        )
    };

    if file.merge_available {
        guidance = prepend_guidance(
            file.merge_guidance.as_deref(),
            &crate::ui_text::t(
                "PrecompiledConflicts",
                "Alternatively, choose one version by giving its mod higher priority: a smaller Priority number, or an earlier alphabetical folder name when neither has an assigned priority.",
            ),
        );
    } else {
        let unavailable = unavailable_guidance(file, visible);
        if !unavailable.is_empty() {
            guidance = format!("{unavailable} {guidance}");
        }
    }

    format!(
        "{}{PARAGRAPH_BREAK}{}{NEWLINE}{}{PARAGRAPH_BREAK}{}",
        crate::ui_text::format_text(
            "PrecompiledConflicts",
            "Competing compiled versions — {0}",
            std::slice::from_ref(&file.input.relative_path),
        ),
        crate::ui_text::t(
            "PrecompiledConflicts",
            "These mods supply competing compiled definitions:"
        ),
        name_list(definitions.iter().filter_map(|index| {
            file.input
                .mods
                .get(*index)
                .map(|source| source.name.as_str())
        })),
        guidance
    )
}

fn scoped_member_report(
    file: &PrecompiledConflictReportFile,
    visible: &[PrecompiledConflictReportFile],
) -> String {
    let defaults = file
        .input
        .relative_path
        .get(..9)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("Defaults\\"));
    let remedy = if file.merge_available {
        file.merge_guidance.clone().unwrap_or_default()
    } else {
        unavailable_guidance(file, visible)
    };
    let title = if defaults {
        crate::ui_text::format_text(
            "ScopedMembers",
            "Competing script starting values — {0}",
            std::slice::from_ref(&file.input.relative_path),
        )
    } else {
        crate::ui_text::format_text(
            "ScopedMembers",
            "Competing script fields — {0}",
            std::slice::from_ref(&file.input.relative_path),
        )
    };
    let explanation = if defaults {
        crate::ui_text::t(
            "ScopedMembers",
            "These mods set different starting values for the same field. Both values cannot be used together.",
        )
    } else {
        crate::ui_text::t(
            "ScopedMembers",
            "These mods define the same field differently, or add it more than once. Independent fields can coexist; these definitions need resolving.",
        )
    };
    let names = name_list(
        file.analysis
            .scoped_member_sources
            .iter()
            .filter_map(|index| {
                file.input
                    .mods
                    .get(*index)
                    .map(|source| source.name.as_str())
            }),
    );

    [title, format!("{explanation}{NEWLINE}{names}"), remedy].join(PARAGRAPH_BREAK)
}

fn unavailable_guidance(
    file: &PrecompiledConflictReportFile,
    visible: &[PrecompiledConflictReportFile],
) -> String {
    if let Some(enumeration) = file.blocking_enum.as_deref() {
        let expected_path = format!("Enums\\{enumeration}");
        let enum_conflict_shown = visible.iter().any(|other| {
            other.input.relative_path == expected_path
                && other.input.category == CategoryId::PrecompiledScript
                && has_enum_conflict_report_from_analysis(other)
        });
        if enum_conflict_shown {
            return crate::ui_text::format_text(
                "BlobMerge",
                "Merge unavailable—see the {0} enum conflict.",
                &[enumeration.to_owned()],
            );
        }
    }

    file.unavailable_guidance.clone().unwrap_or_default()
}

fn has_enum_conflict_report_from_analysis(file: &PrecompiledConflictReportFile) -> bool {
    file.input
        .relative_path
        .get(..6)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("Enums\\"))
        && file.analysis.enum_conflict_sources.len() > 1
}

fn enabled_priority_definitions(file: &PrecompiledConflictReportFile) -> Vec<usize> {
    file.analysis
        .enabled_sources
        .iter()
        .copied()
        .filter(|index| {
            file.input
                .mods
                .get(*index)
                .is_some_and(|source| source.has_precompiled_priority_conflict_definition())
        })
        .collect()
}

fn body_name(file: &PrecompiledConflictReportFile) -> String {
    let names = if let Some(winner) = file.analysis.winning_body {
        file.input
            .mods
            .get(winner)
            .map(|source| vec![source.name.as_str()])
            .unwrap_or_default()
    } else {
        enabled_priority_definitions(file)
            .iter()
            .filter_map(|index| {
                file.input
                    .mods
                    .get(*index)
                    .map(|source| source.name.as_str())
            })
            .collect()
    };
    ordered_names(names).join(", ")
}

fn is_mod_io(file: &PrecompiledConflictReportFile, source_index: usize) -> bool {
    let Some(source) = file.input.mods.get(source_index) else {
        return false;
    };
    let projected = PrecompiledConflictSource {
        name: source.name.clone(),
        is_external: source.is_external,
        loose_script_kinds: source.loose_script_kinds,
        precompiled_script_kinds: source.precompiled_script_kinds,
        is_loose_script_vanilla_equivalent: source.is_loose_script_vanilla_equivalent,
    };
    let setting = file
        .input
        .load_order
        .as_deref()
        .unwrap_or_default()
        .iter()
        .find(|setting| setting.mod_name.eq_ignore_ascii_case(&source.name));
    is_mod_io_source(&projected, setting)
}

fn function_list(items: &[(usize, Vec<usize>)], files: &[PrecompiledConflictReportFile]) -> String {
    let mut ordered = items.to_vec();
    ordered.sort_by(|left, right| {
        ordinal_ignore_case_cmp(
            &files[left.0].input.relative_path,
            &files[right.0].input.relative_path,
        )
    });

    ordered
        .iter()
        .map(|(file_index, sources)| {
            let file = &files[*file_index];
            format!(
                "    - {}{NEWLINE}{}",
                file.input.relative_path,
                name_list(sources.iter().filter_map(|index| {
                    file.input
                        .mods
                        .get(*index)
                        .map(|source| source.name.as_str())
                }))
                .lines()
                .map(|line| format!("    {line}"))
                .collect::<Vec<_>>()
                .join(NEWLINE)
            )
        })
        .collect::<Vec<_>>()
        .join(NEWLINE)
}

fn name_list<'a>(names: impl IntoIterator<Item = &'a str>) -> String {
    ordered_names(names)
        .iter()
        .map(|name| format!("    - {name}"))
        .collect::<Vec<_>>()
        .join(NEWLINE)
}

fn ordered_names<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut unique: Vec<String> = Vec::new();
    for name in names {
        if !unique
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(name))
        {
            unique.push(name.to_owned());
        }
    }
    unique.sort_by(|left, right| {
        game_alphabetical_cmp(sort_name(left), sort_name(right))
            .then_with(|| ordinal_cmp(left, right))
    });
    unique
}

fn sort_name(name: &str) -> &str {
    if name
        .get(..3)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("mod"))
    {
        &name[3..]
    } else {
        name
    }
}

/// C# `LoadOrderComparer.CompareAlphabetically`: ordinal comparison of
/// invariant-lowercase strings. UTF-16 ordering is used to match .NET ordinal.
fn game_alphabetical_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    left.to_lowercase()
        .encode_utf16()
        .cmp(right.to_lowercase().encode_utf16())
}

/// Approximate `StringComparer.OrdinalIgnoreCase` using invariant lowercase
/// and .NET-compatible UTF-16 code-unit ordering. Inputs in this index are
/// normally ASCII paths/mod identifiers; Unicode edge cases remain a
/// differential-test target.
fn ordinal_ignore_case_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    left.to_lowercase()
        .encode_utf16()
        .cmp(right.to_lowercase().encode_utf16())
}

fn ordinal_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    left.encode_utf16().cmp(right.encode_utf16())
}

fn prepend_guidance(guidance: Option<&str>, remedy: &str) -> String {
    match guidance.filter(|value| !value.is_empty()) {
        Some(value) => format!("{value} {remedy}"),
        None => remedy.to_owned(),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::mod_file_conflict_analysis::ModFileConflictSource;
    use crate::script_symbols::ScriptSymbolKind;

    pub(crate) fn source(
        name: &str,
        compiled: u16,
        loose: u16,
        external: bool,
    ) -> ModFileConflictSource {
        ModFileConflictSource {
            name: name.to_owned(),
            is_external: external,
            precompiled_script_kinds: ScriptSymbolKind::from_bits(compiled),
            loose_script_kinds: ScriptSymbolKind::from_bits(loose),
            ..ModFileConflictSource::default()
        }
    }

    pub(crate) fn input(path: &str, mods: Vec<ModFileConflictSource>) -> ModFileConflictInput {
        ModFileConflictInput {
            relative_path: path.to_owned(),
            category: CategoryId::PrecompiledScript,
            mods,
            load_order: None,
            load_order_valid: None,
            xml_override_policy_suppresses_conflict: false,
            xml_has_no_active_variant_pair: false,
        }
    }

    pub(crate) fn report_file(
        input: ModFileConflictInput,
        analysis: ModFileConflictAnalysis,
    ) -> PrecompiledConflictReportFile {
        PrecompiledConflictReportFile::new(input, analysis)
    }

    pub(crate) fn analysis(
        enabled: &[usize],
        _priority: &[usize],
        blocked: &[usize],
        bypassed: &[usize],
        scoped: &[usize],
        winning: Option<usize>,
        is_scoped: bool,
        has_conflict: bool,
    ) -> ModFileConflictAnalysis {
        ModFileConflictAnalysis {
            enabled_sources: enabled.to_vec(),
            blocked_blob_wrappers: blocked.to_vec(),
            bypassed_loose_sources: bypassed.to_vec(),
            scoped_member_sources: scoped.to_vec(),
            winning_body: winning,
            is_scoped_member: is_scoped,
            has_conflict,
            ..ModFileConflictAnalysis::default()
        }
    }

    #[test]
    fn has_report_requires_precompiled_category_and_multiple_mods() {
        let mut item = report_file(
            input(
                "Functions\\F",
                vec![source("modA", 4, 0, false), source("modB", 4, 0, false)],
            ),
            analysis(&[0, 1], &[0, 1], &[], &[], &[], None, false, true),
        );
        assert!(has_precompiled_conflict_report(&item));
        item.input.category = CategoryId::Script;
        assert!(!has_precompiled_conflict_report(&item));
        item.input.category = CategoryId::PrecompiledScript;
        item.input.mods.truncate(1);
        assert!(!has_precompiled_conflict_report(&item));
    }

    #[test]
    fn scoped_member_report_lists_sources_and_uses_merge_guidance() {
        let item = report_file(
            input(
                "Fields\\CActor\\health",
                vec![source("modZ", 1, 0, false), source("modA", 1, 0, false)],
            ),
            analysis(&[0, 1], &[], &[], &[], &[0, 1], None, true, true),
        )
        .with_merge_guidance("Merge-ready guidance");
        let reports = format_precompiled_conflict_reports(&[item]);
        assert_eq!(reports.len(), 1);
        assert!(reports[0].contains("Competing script fields — Fields\\CActor\\health"));
        assert!(reports[0].contains("    - modA\n    - modZ"));
        assert!(reports[0].ends_with("Merge-ready guidance"));
    }

    #[test]
    fn defaults_report_uses_starting_value_wording() {
        let item = report_file(
            input(
                "Defaults\\CActor\\health",
                vec![source("modA", 1, 0, false), source("modB", 1, 0, false)],
            ),
            analysis(&[0, 1], &[], &[], &[], &[0, 1], None, true, true),
        );
        let reports = format_precompiled_conflict_reports(&[item]);
        assert!(reports[0].contains("Competing script starting values"));
        assert!(reports[0].contains("Both values cannot be used together."));
    }

    #[test]
    fn blocked_wrapper_report_splits_mod_io_and_conventional_groups() {
        let first_input = input(
            "Functions\\CActor\\Tick",
            vec![
                source("modBody [Mod.io #1]", 4, 0, true),
                source("modWrapper", 128, 0, false),
            ],
        );
        let first = report_file(
            first_input,
            analysis(&[0, 1], &[0], &[1], &[], &[], Some(0), false, true),
        );
        let reports = format_precompiled_conflict_reports(&[first]);
        assert_eq!(reports.len(), 1);
        assert!(reports[0].contains("The mod.io implementation from modBody [Mod.io #1] skips these conventional mods' compiled additions"));
        assert!(reports[0].contains("Use a conventional installation"));
    }

    #[test]
    fn blocked_wrapper_report_recommends_mod_io_priority_for_mod_io_wrappers() {
        let mut body = source("modBody [Mod.io #1]", 1, 0, true);
        let mut wrapper = source("modWrapper [Mod.io #2]", 2, 0, true);
        body.is_external = true;
        wrapper.is_external = true;
        let item = report_file(
            input("Functions\\CActor\\Tick", vec![body, wrapper]),
            analysis(&[0, 1], &[0], &[1], &[], &[], Some(0), false, true),
        );
        let reports = format_precompiled_conflict_reports(&[item]);
        assert!(reports[0].contains(
            "move the listed mods ahead of modBody [Mod.io #1] in the mod.io load order"
        ));
    }

    #[test]
    fn bypassed_loose_changes_are_reported_and_warn_priority_is_insufficient() {
        let item = report_file(
            input(
                "Functions\\CActor\\Tick",
                vec![
                    source("modBody", 4, 0, false),
                    source("modLoose", 0, 4, false),
                ],
            ),
            analysis(&[0, 1], &[0], &[], &[1], &[], Some(0), false, true),
        );
        let reports = format_precompiled_conflict_reports(&[item]);
        assert!(reports[0].contains(
            "modBody's compiled version prevents these loose-script changes from running"
        ));
        assert!(reports[0].contains("Changing priority cannot restore these loose-script changes."));
        assert!(reports[0].contains("modLoose"));
    }

    #[test]
    fn mixed_blocked_and_loose_report_shows_merge_guidance_once() {
        let item = report_file(
            input(
                "Functions\\CActor\\Tick",
                vec![
                    source("modBody", 4, 0, false),
                    source("modWrapper", 128, 0, false),
                    source("modLoose", 0, 4, false),
                ],
            ),
            analysis(&[0, 1, 2], &[0], &[1], &[2], &[], Some(0), false, true),
        )
        .with_merge_guidance("Create a selected merge first.");
        let reports = format_precompiled_conflict_reports(&[item]);
        assert_eq!(
            reports[0].matches("Create a selected merge first.").count(),
            1
        );
        assert!(reports[0].contains("This priority change does not restore loose-script changes."));
    }

    #[test]
    fn competing_versions_report_uses_mod_io_guidance() {
        let item = report_file(
            input(
                "Types\\CActor",
                vec![
                    source("modA [Mod.io #1]", 4, 0, true),
                    source("modB [Mod.io #2]", 4, 0, true),
                ],
            ),
            analysis(&[0, 1], &[0, 1], &[], &[], &[], None, false, true),
        );
        let reports = format_precompiled_conflict_reports(&[item]);
        assert!(reports[0].contains("Competing compiled versions — Types\\CActor"));
        assert!(reports[0].contains("mod.io load order (a smaller priority number)"));
    }

    #[test]
    fn competing_versions_report_explains_mixed_mod_io_and_conventional_sources() {
        let item = report_file(
            input(
                "Types\\CActor",
                vec![
                    source("modA [Mod.io #1]", 4, 0, true),
                    source("modB", 4, 0, false),
                ],
            ),
            analysis(&[0, 1], &[0, 1], &[], &[], &[], None, false, true),
        );
        let reports = format_precompiled_conflict_reports(&[item]);
        assert!(reports[0]
            .contains("An enabled mod.io version has priority over conventional versions."));
    }

    #[test]
    fn unavailable_guidance_points_to_visible_blocking_enum_report() {
        let blocked = report_file(
            input(
                "Functions\\CActor\\Tick",
                vec![source("modA", 4, 0, false), source("modB", 128, 0, false)],
            ),
            analysis(&[0, 1], &[0], &[1], &[], &[], Some(0), false, true),
        )
        .with_blocking_enum("EWeaponType")
        .with_unavailable_guidance("Detailed unavailable reason");
        let mut enum_input = input(
            "Enums\\EWeaponType",
            vec![source("modA", 1, 0, false), source("modB", 1, 0, false)],
        );
        enum_input.mods[0].enum_additions = Some(Vec::new());
        enum_input.mods[1].enum_additions = Some(Vec::new());
        let mut enum_analysis = ModFileConflictAnalysis::default();
        enum_analysis.enum_conflict_sources = vec![0, 1];
        let enum_file = report_file(enum_input, enum_analysis);
        let reports = format_precompiled_conflict_reports(&[blocked, enum_file]);
        assert!(reports[0].contains("Merge unavailable—see the EWeaponType enum conflict."));
        assert!(!reports[0].contains("Detailed unavailable reason"));
    }

    #[test]
    fn unavailable_guidance_falls_back_when_enum_report_is_not_visible() {
        let item = report_file(
            input(
                "Functions\\CActor\\Tick",
                vec![source("modA", 4, 0, false), source("modB", 128, 0, false)],
            ),
            analysis(&[0, 1], &[0], &[1], &[], &[], Some(0), false, true),
        )
        .with_blocking_enum("EWeaponType")
        .with_unavailable_guidance("The enum dependency is unresolved.");
        let reports = format_precompiled_conflict_reports(&[item]);
        assert!(reports[0].contains("The enum dependency is unresolved."));
    }

    #[test]
    fn grouped_reports_are_sorted_by_body_name_and_paths_are_sorted_case_insensitively() {
        let b = report_file(
            input(
                "Functions\\Z.ws",
                vec![
                    source("modBBody", 1, 0, false),
                    source("modBLoose", 0, 1, false),
                ],
            ),
            analysis(&[0, 1], &[0], &[], &[1], &[], Some(0), false, true),
        );
        let a = report_file(
            input(
                "Functions\\a.ws",
                vec![
                    source("modABody", 1, 0, false),
                    source("modALoose", 0, 1, false),
                ],
            ),
            analysis(&[0, 1], &[0], &[], &[1], &[], Some(0), false, true),
        );
        let reports = format_precompiled_conflict_reports(&[b, a]);
        assert_eq!(reports.len(), 2);
        assert!(reports[0].contains("modABody"));
        assert!(reports[1].contains("modBBody"));
    }

    #[test]
    fn merge_guidance_is_prepended_for_single_kind_reports() {
        let item = report_file(
            input(
                "Functions\\CActor\\Tick",
                vec![
                    source("modBody", 4, 0, false),
                    source("modLoose", 0, 4, false),
                ],
            ),
            analysis(&[0, 1], &[0], &[], &[1], &[], Some(0), false, true),
        )
        .with_merge_guidance("Merge readiness details.");
        let reports = format_precompiled_conflict_reports(&[item]);
        // The fixture has no blocked wrapper, so this is the non-mixed form:
        // C# prepends the guidance to the section remedy with a single space.
        assert!(reports[0].contains(
            "Merge readiness details. Changing priority cannot restore these loose-script changes."
        ));
        assert_eq!(reports[0].matches("Merge readiness details.").count(), 1);
    }

    #[test]
    fn ordinary_file_entries_do_not_generate_precompiled_reports() {
        let mut item = report_file(
            input(
                "scripts\\foo.ws",
                vec![source("modA", 4, 0, false), source("modB", 4, 0, false)],
            ),
            analysis(&[0, 1], &[0, 1], &[], &[], &[], None, false, true),
        );
        item.input.category = CategoryId::Script;
        assert!(format_precompiled_conflict_reports(&[item]).is_empty());
    }

    #[test]
    fn report_source_order_uses_mod_prefix_stripping_and_ordinal_tiebreak() {
        let names = ordered_names(["modB", "A", "modA", "b"]);
        assert_eq!(names, vec!["A", "modA", "b", "modB"]);
    }

    #[test]
    fn mod_io_detection_uses_external_identity_and_name_marker() {
        let item = report_file(
            input(
                "Types\\CActor",
                vec![
                    source("plain", 4, 0, true),
                    source("modX [Mod.io #42]", 4, 0, false),
                ],
            ),
            analysis(&[0, 1], &[0, 1], &[], &[], &[], None, false, true),
        );
        assert!(is_mod_io(&item, 0));
        assert!(is_mod_io(&item, 1));
    }
}

#[cfg(test)]
mod localization_tests {
    use super::*;

    #[test]
    fn reports_render_through_the_ui_text_catalog() {
        // The competing-versions report must flow through `UiText.Format`, so
        // an installed translation for its catalog key changes the output.
        let item = super::tests::report_file(
            super::tests::input(
                "Types\\CActor",
                vec![
                    super::tests::source("modA [Mod.io #1]", 4, 0, true),
                    super::tests::source("modB [Mod.io #2]", 4, 0, true),
                ],
            ),
            super::tests::analysis(&[0, 1], &[0, 1], &[], &[], &[], None, false, true),
        );

        let english = format_precompiled_conflict_reports(std::slice::from_ref(&item));
        assert!(english[0].contains("These mods supply competing compiled definitions:"));

        let english_line = "These mods supply competing compiled definitions:";
        let mut strings = std::collections::HashMap::new();
        strings.insert(
            crate::ui_text::key("PrecompiledConflicts", english_line),
            "UEBERSETZT: mods liefern konkurrierende Definitionen:".to_owned(),
        );
        let pack = crate::ui_text::LanguagePack {
            code: "de-DE".to_owned(),
            name: "Test German".to_owned(),
            strings,
        };
        crate::ui_text::set_language(pack);

        let translated = format_precompiled_conflict_reports(std::slice::from_ref(&item));
        assert!(translated[0].contains("UEBERSETZT: mods liefern konkurrierende Definitionen:"));
        assert!(!translated[0].contains(english_line));

        // Restore the default English pack for the other tests.
        crate::ui_text::set_language(crate::ui_text::LanguagePack::english());
        let restored = format_precompiled_conflict_reports(std::slice::from_ref(&item));
        assert!(restored[0].contains(english_line));
    }
}
