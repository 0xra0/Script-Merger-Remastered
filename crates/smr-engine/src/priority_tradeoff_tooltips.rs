//! `FileIndex/PriorityTradeoffToolTips.cs` — changing priority to win one
//! resource can lose another; show that trade-off before the user changes
//! the order.
//!
//! The C# keys its link table by `ModFile` reference; the Rust port keys by
//! the lower-cased relative path and bundle name (documented difference).

use std::collections::HashMap;

use crate::file_hash::FileHash;
use crate::mod_file::ModFile;
use crate::mod_file_categories::CategoryId;
use crate::precompiled_conflict_analysis::{
    analyze_precompiled_conflicts, compare_known_order, is_mod_io_source, PrecompiledConflictSource,
};

#[derive(Debug, Clone, PartialEq, Eq)]
struct Link {
    mod_name: String,
    other_mod: String,
    related_path: String,
    is_wrapper_asset: bool,
}

#[derive(Debug, Clone)]
struct Asset {
    file_key: String,
    file_relative_path: String,
    /// The C# asset category; kept for shape parity with the reference.
    #[allow(dead_code)]
    file_category: CategoryId,
    sources: Vec<FileHash>,
    winner_name: String,
}

/// `PriorityTradeoffToolTips`.
#[derive(Debug, Default)]
pub struct PriorityTradeoffToolTips {
    links: HashMap<String, HashMap<String, Vec<Link>>>,
}

/// Case-insensitive mod-file identity key.
fn file_key(file: &ModFile) -> String {
    format!(
        "{}\0{}",
        file.relative_path.to_ascii_lowercase(),
        file.bundle_name
            .as_deref()
            .unwrap_or_default()
            .to_ascii_lowercase()
    )
}

fn to_conflict_source(source: &FileHash) -> PrecompiledConflictSource {
    PrecompiledConflictSource {
        name: source.name.clone(),
        is_external: source.is_external(),
        loose_script_kinds: source.loose_script_kinds,
        precompiled_script_kinds: source.precompiled_script_kinds,
        is_loose_script_vanilla_equivalent: source.is_loose_script_vanilla_equivalent,
    }
}

impl PriorityTradeoffToolTips {
    /// `PriorityTradeoffToolTips.Empty`.
    pub fn empty() -> Self {
        Self::default()
    }

    /// A trade-off is actionable only when both mods belong to an order the
    /// user can reverse.
    pub fn build(
        files: &[&ModFile],
        settings: &[crate::load_order::ModLoadSetting],
        order_known: bool,
    ) -> Self {
        let mut result = Self::default();

        if !order_known {
            return result;
        }

        let mut inputs: Vec<&ModFile> = Vec::new();
        let mut seen_keys: Vec<String> = Vec::new();
        for file in files {
            let key = file_key(file);
            if !seen_keys.contains(&key) {
                seen_keys.push(key);
                inputs.push(file);
            }
        }

        let mut by_name: HashMap<String, crate::blob_dependency_analysis::BlobModLoadSetting> =
            HashMap::new();
        for setting in settings {
            if setting.mod_name.trim().is_empty() {
                continue;
            }

            let key = setting.mod_name.to_ascii_lowercase();
            by_name.entry(key).or_insert_with(|| {
                crate::blob_dependency_analysis::BlobModLoadSetting::from_canonical(setting)
            });
        }

        let setting_of =
            |source: &FileHash| -> Option<&crate::blob_dependency_analysis::BlobModLoadSetting> {
                by_name.get(&source.name.to_ascii_lowercase())
            };

        let priority_linked_source = |source: &FileHash| -> bool {
            source.name.to_ascii_lowercase().starts_with("mod")
                && source.is_external() == setting_of(source).is_some_and(|s| s.is_external)
                && (source
                    .runtime_order_name
                    .as_deref()
                    .is_none_or(|runtime| runtime.eq_ignore_ascii_case(&source.name)))
        };

        let enabled = |source: &FileHash| -> bool {
            match setting_of(source) {
                None => true,
                Some(setting) => setting.state_known && setting.is_enabled == Some(true),
            }
        };

        let compare = |left: &FileHash, right: &FileHash| -> Option<i32> {
            compare_known_order(
                &to_conflict_source(left),
                setting_of(left),
                &to_conflict_source(right),
                setting_of(right),
            )
        };

        let mut assets_by_mod: HashMap<String, Vec<Asset>> = HashMap::new();

        for file in inputs.iter().copied().filter(|file| {
            file.category() == CategoryId::BundleNotMergeable && file.is_bundle_content()
        }) {
            if file.mods.iter().any(|source| {
                !priority_linked_source(source)
                    || setting_of(source).is_some_and(|s| !s.state_known)
            }) {
                continue;
            }

            // Enabled sources grouped case-insensitively, keeping the first.
            let mut active: Vec<FileHash> = Vec::new();
            for source in file.mods.iter().filter(|source| enabled(source)) {
                if !active
                    .iter()
                    .any(|existing| existing.name.eq_ignore_ascii_case(&source.name))
                {
                    active.push(source.clone());
                }
            }

            if active.len() < 2 {
                continue;
            }

            let winner = active.iter().enumerate().find_map(|(index, candidate)| {
                active
                    .iter()
                    .enumerate()
                    .all(|(other_index, other)| {
                        index == other_index
                            || compare(candidate, other).is_some_and(|value| value < 0)
                    })
                    .then(|| candidate.name.clone())
            });

            let winner_name = match winner {
                Some(winner) => winner,
                None => continue,
            };

            let asset = Asset {
                file_key: file_key(file),
                file_relative_path: file.relative_path.clone(),
                file_category: file.category(),
                sources: active,
                winner_name,
            };

            for source in &asset.sources {
                assets_by_mod
                    .entry(source.name.to_ascii_lowercase())
                    .or_default()
                    .push(asset.clone());
            }
        }

        for symbol in inputs
            .iter()
            .copied()
            .filter(|file| file.category() == CategoryId::PrecompiledScript && file.mods.len() > 1)
        {
            if symbol
                .mods
                .iter()
                .any(|source| source.name.trim().is_empty())
            {
                continue;
            }

            let sources: Vec<PrecompiledConflictSource> =
                symbol.mods.iter().map(to_conflict_source).collect();
            let settings_values: Vec<crate::blob_dependency_analysis::BlobModLoadSetting> =
                by_name.values().cloned().collect();
            let analysis = analyze_precompiled_conflicts(&sources, &settings_values, true);
            let body_index = analysis.winning_body;

            let Some(body_index) = body_index else {
                continue;
            };
            let body = &symbol.mods[body_index];
            if !priority_linked_source(body) {
                continue;
            }

            let wrappers = analysis
                .compatible_blob_wrappers
                .iter()
                .copied()
                .chain(analysis.blocked_blob_wrappers.iter().copied());

            for wrapper_index in wrappers {
                let wrapper = &symbol.mods[wrapper_index];
                let body_setting = setting_of(body);
                let wrapper_setting = setting_of(wrapper);

                if wrapper.has_precompiled_priority_conflict_definition()
                    || !priority_linked_source(wrapper)
                    || is_mod_io_source(&sources[body_index], body_setting)
                        != is_mod_io_source(&sources[wrapper_index], wrapper_setting)
                {
                    continue;
                }

                let Some(assets) = assets_by_mod.get(&wrapper.name.to_ascii_lowercase()) else {
                    continue;
                };

                let compatible = analysis.compatible_blob_wrappers.contains(&wrapper_index);

                for asset in assets {
                    let Some(body_asset) = asset
                        .sources
                        .iter()
                        .find(|source| source.name.eq_ignore_ascii_case(&body.name))
                    else {
                        continue;
                    };

                    // The C# `First` would throw for a missing wrapper source;
                    // the Rust port skips the asset instead (documented).
                    let Some(wrapper_asset) = asset
                        .sources
                        .iter()
                        .find(|source| source.name.eq_ignore_ascii_case(&wrapper.name))
                    else {
                        continue;
                    };

                    if body_asset.hash.as_deref().is_some_and(|hash| {
                        wrapper_asset
                            .hash
                            .as_deref()
                            .is_some_and(|other| hash.eq_ignore_ascii_case(other))
                    }) {
                        continue;
                    }

                    let winner_matches = compatible
                        && asset.winner_name.eq_ignore_ascii_case(&wrapper.name)
                        || !compatible && asset.winner_name.eq_ignore_ascii_case(&body.name);
                    if !winner_matches {
                        continue;
                    }

                    result.add(
                        &asset.file_key,
                        &body_asset.name,
                        Link {
                            mod_name: body_asset.name.clone(),
                            other_mod: wrapper_asset.name.clone(),
                            related_path: function_name(&symbol.relative_path),
                            is_wrapper_asset: false,
                        },
                    );
                    result.add(
                        &asset.file_key,
                        &wrapper_asset.name,
                        Link {
                            mod_name: wrapper_asset.name.clone(),
                            other_mod: body_asset.name.clone(),
                            related_path: function_name(&symbol.relative_path),
                            is_wrapper_asset: true,
                        },
                    );

                    if !compatible {
                        result.add(
                            &file_key(symbol),
                            &wrapper.name,
                            Link {
                                mod_name: wrapper.name.clone(),
                                other_mod: body.name.clone(),
                                related_path: asset.file_relative_path.clone(),
                                is_wrapper_asset: false,
                            },
                        );
                    }
                }
            }
        }

        result
    }

    fn add(&mut self, file_key: &str, source_name: &str, link: Link) {
        let sources = self.links.entry(file_key.to_owned()).or_default();
        let notes = sources.entry(source_name.to_ascii_lowercase()).or_default();
        notes.push(link);
    }

    /// `Describe`: the tooltip for changing the priority of `source` within
    /// `file`'s conflict.
    pub fn describe(&self, file: &ModFile, source: &FileHash) -> String {
        if source.name.is_empty() {
            return String::new();
        }

        let Some(sources) = self.links.get(&file_key(file)) else {
            return String::new();
        };
        let Some(notes) = sources.get(&source.name.to_ascii_lowercase()) else {
            return String::new();
        };

        // Group by other mod in game-alphabetical order, then by role with
        // non-wrapper assets first.
        let mut by_other: Vec<(String, Vec<&Link>)> = Vec::new();
        for note in notes {
            match by_other
                .iter_mut()
                .find(|(name, _)| name.eq_ignore_ascii_case(&note.other_mod))
            {
                Some((_, group)) => group.push(note),
                None => by_other.push((note.other_mod.clone(), vec![note])),
            }
        }
        by_other.sort_by(|left, right| game_alphabetical_cmp(&left.0, &right.0));

        let mut paragraphs: Vec<String> = Vec::new();

        for (other_mod, group) in &by_other {
            let mut by_role: Vec<(bool, Vec<&Link>)> = Vec::new();
            for note in group {
                match by_role
                    .iter_mut()
                    .find(|(flag, _)| *flag == note.is_wrapper_asset)
                {
                    Some((_, role_group)) => role_group.push(note),
                    None => by_role.push((note.is_wrapper_asset, vec![note])),
                }
            }
            by_role.sort_by_key(|(flag, _)| *flag);

            for (is_wrapper_asset, role_group) in &by_role {
                let role_mod = role_group.first().expect("non-empty role").mod_name.clone();
                let mut related: Vec<String> = Vec::new();
                for note in role_group {
                    if !related
                        .iter()
                        .any(|existing| existing.eq_ignore_ascii_case(&note.related_path))
                    {
                        related.push(note.related_path.clone());
                    }
                }
                related.sort_by(|left, right| ordinal_ignore_case_cmp(left, right));

                if file.category() == CategoryId::PrecompiledScript {
                    paragraphs.push(if related.len() == 1 {
                        crate::ui_text::format_text(
                            "PriorityTradeoffs",
                            "Giving {0} higher priority than {1} restores this wrapper, but selects its version of {2} instead of {1}'s.",
                            &[role_mod.clone(), other_mod.clone(), related[0].clone()],
                        )
                    } else {
                        format!(
                            "{}\n{}",
                            crate::ui_text::format_text(
                                "PriorityTradeoffs",
                                "Giving {0} higher priority than {1} restores this wrapper, but selects its versions of these files instead of {1}'s:",
                                &[role_mod.clone(), other_mod.clone()],
                            ),
                            indented_list(&related)
                        )
                    });
                } else if *is_wrapper_asset {
                    paragraphs.push(if related.len() == 1 {
                        crate::ui_text::format_text(
                            "PriorityTradeoffs",
                            "Giving {0} higher priority than {1} selects its version of this file and allows its {2} wrapper to run.",
                            &[role_mod.clone(), other_mod.clone(), related[0].clone()],
                        )
                    } else {
                        format!(
                            "{}\n{}",
                            crate::ui_text::format_text(
                                "PriorityTradeoffs",
                                "Giving {0} higher priority than {1} selects its version of this file and allows these wrappers to run:",
                                &[role_mod.clone(), other_mod.clone()],
                            ),
                            indented_list(&related)
                        )
                    });
                } else {
                    paragraphs.push(if related.len() == 1 {
                        crate::ui_text::format_text(
                            "PriorityTradeoffs",
                            "Giving {0} higher priority than {1} selects its version of this file, but skips {1}'s {2} wrapper.",
                            &[role_mod.clone(), other_mod.clone(), related[0].clone()],
                        )
                    } else {
                        format!(
                            "{}\n{}",
                            crate::ui_text::format_text(
                                "PriorityTradeoffs",
                                "Giving {0} higher priority than {1} selects its version of this file, but skips these wrappers from {1}:",
                                &[role_mod.clone(), other_mod.clone()],
                            ),
                            indented_list(&related)
                        )
                    });
                }
            }
        }

        paragraphs.join("\n\n")
    }
}

/// `PriorityTradeoffToolTips.FunctionName`.
fn function_name(path: &str) -> String {
    let normalized = path.replace('/', "\\");

    if normalized.to_ascii_lowercase().starts_with("functions\\") {
        normalized[10..].replace('\\', ".")
    } else {
        normalized
    }
}

fn indented_list(values: &[String]) -> String {
    values
        .iter()
        .map(|value| format!("    - {value}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Approximate `LoadOrderComparer.GameAlphabeticalComparer` with invariant
/// lowercase UTF-16 ordering.
fn game_alphabetical_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    left.to_lowercase()
        .encode_utf16()
        .cmp(right.to_lowercase().encode_utf16())
}

fn ordinal_ignore_case_cmp(left: &str, right: &str) -> std::cmp::Ordering {
    left.to_lowercase()
        .encode_utf16()
        .cmp(right.to_lowercase().encode_utf16())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::load_order::ModLoadSetting;
    use crate::script_symbols::ScriptSymbolKind;

    fn setting(name: &str, priority: i32, enabled: bool) -> ModLoadSetting {
        ModLoadSetting {
            mod_name: name.to_owned(),
            vk: None,
            is_enabled: Some(enabled),
            priority: Some(priority),
            is_external: false,
            state_known: true,
            mod_io_id: 0,
            origin: None,
        }
    }

    fn bundle_file(path: &str, mods: &[&str]) -> ModFile {
        let mut file = ModFile::new(path, Some("packed.bundle"));
        file.set_indexed_category_override(Some(CategoryId::BundleNotMergeable));
        file.mods = mods.iter().map(|name| FileHash::new(*name)).collect();
        file
    }

    fn symbol_file(path: &str, kinds: &[ScriptSymbolKind]) -> ModFile {
        let mut file = ModFile::new(path, None);
        file.set_indexed_category_override(Some(CategoryId::PrecompiledScript));
        file.mods = kinds
            .iter()
            .zip(["modA", "modB"])
            .map(|(kind, name)| {
                let mut source = FileHash::new(name);
                source.precompiled_script_kinds = *kind;
                source
            })
            .collect();
        file
    }

    #[test]
    fn build_without_a_known_order_is_empty() {
        let file = bundle_file("content\\x.bundle", &["modA", "modB"]);
        let settings = vec![setting("modA", 0, true), setting("modB", 1, true)];

        let tooltips = PriorityTradeoffToolTips::build(&[&file], &settings, false);

        assert!(tooltips.describe(&file, &FileHash::new("modA")).is_empty());
    }

    #[test]
    fn bundle_assets_register_without_wrapper_symbols() {
        let file = bundle_file("content\\x.bundle", &["modA", "modB"]);
        let settings = vec![setting("modA", 0, true), setting("modB", 1, true)];

        let tooltips = PriorityTradeoffToolTips::build(&[&file], &settings, true);

        // No wrapper links yet, so every describe is empty.
        assert!(tooltips.describe(&file, &FileHash::new("modA")).is_empty());
        assert!(tooltips.describe(&file, &FileHash::new("modB")).is_empty());

        // External or non-mod sources are not priority linked.
        let mut external = bundle_file("content\\y.bundle", &["modA", "modB"]);
        external.mods[0].source_directory = Some("/elsewhere".to_owned());
        let tooltips = PriorityTradeoffToolTips::build(&[&external], &settings, true);
        assert!(tooltips
            .describe(&external, &FileHash::new("modB"))
            .is_empty());
    }

    #[test]
    fn disabled_or_unresolved_sources_are_ignored() {
        // Only one enabled source: no asset.
        let file = bundle_file("content\\x.bundle", &["modA", "modB"]);
        let settings = vec![setting("modA", 0, true), setting("modB", 1, false)];
        let tooltips = PriorityTradeoffToolTips::build(&[&file], &settings, true);
        assert!(tooltips.describe(&file, &FileHash::new("modA")).is_empty());

        // A source with unknown state skips the whole file.
        let mut unknown = setting("modB", 1, true);
        unknown.state_known = false;
        let settings = vec![setting("modA", 0, true), unknown];
        let tooltips = PriorityTradeoffToolTips::build(&[&file], &settings, true);
        assert!(tooltips.describe(&file, &FileHash::new("modA")).is_empty());
    }

    #[test]
    fn blocked_wrapper_produces_trade_off_paragraphs() {
        let bundle = bundle_file("content\\x.bundle", &["modA", "modB"]);
        let symbol = symbol_file(
            "Functions\\combat.ws",
            &[
                ScriptSymbolKind::CLASS_FUNCTION,
                ScriptSymbolKind::WRAPPED_FUNCTION,
            ],
        );
        let settings = vec![setting("modA", 0, true), setting("modB", 1, true)];

        let tooltips = PriorityTradeoffToolTips::build(&[&bundle, &symbol], &settings, true);

        // The losing bundle side (modB) learns that raising modA restores the
        // wrapper... from modB's perspective the wrapper role is the mod.
        let loser = tooltips.describe(&bundle, &FileHash::new("modB"));
        assert!(
            loser.contains("allows its combat.ws wrapper to run"),
            "{loser}"
        );
        assert!(loser.contains("modB higher priority than modA"), "{loser}");

        // The winning side (modA) learns the cost of keeping priority.
        let winner = tooltips.describe(&bundle, &FileHash::new("modA"));
        assert!(
            winner.contains("skips modB's combat.ws wrapper"),
            "{winner}"
        );
        assert!(
            winner.contains("modA higher priority than modB"),
            "{winner}"
        );

        // The wrapper symbol itself points at the bundle file.
        let wrapper = tooltips.describe(&symbol, &FileHash::new("modB"));
        assert!(wrapper.contains("restores this wrapper"), "{wrapper}");
        assert!(wrapper.contains("content\\x.bundle"), "{wrapper}");

        // The body source of the symbol has no link of its own.
        assert!(tooltips
            .describe(&symbol, &FileHash::new("modA"))
            .is_empty());
    }

    #[test]
    fn identical_hashes_and_compatible_wrappers_produce_no_links() {
        // Same content hash for both bundle sources: nothing to trade off.
        let mut bundle = bundle_file("content\\x.bundle", &["modA", "modB"]);
        for source in &mut bundle.mods {
            source.hash = Some("ABC".to_owned());
        }
        let symbol = symbol_file(
            "Functions\\combat.ws",
            &[
                ScriptSymbolKind::CLASS_FUNCTION,
                ScriptSymbolKind::WRAPPED_FUNCTION,
            ],
        );
        let settings = vec![setting("modA", 0, true), setting("modB", 1, true)];

        let tooltips = PriorityTradeoffToolTips::build(&[&bundle, &symbol], &settings, true);
        assert!(tooltips
            .describe(&bundle, &FileHash::new("modB"))
            .is_empty());

        // A wrapper without the wrapped-function flag is never considered.
        let plain_symbol = symbol_file(
            "Functions\\plain.ws",
            &[
                ScriptSymbolKind::CLASS_FUNCTION,
                ScriptSymbolKind::CLASS_FUNCTION,
            ],
        );
        let tooltips = PriorityTradeoffToolTips::build(&[&bundle, &plain_symbol], &settings, true);
        assert!(tooltips
            .describe(&bundle, &FileHash::new("modB"))
            .is_empty());
    }

    #[test]
    fn function_names_are_dotted_and_listed_indent() {
        assert_eq!(function_name("Functions\\combat.ws"), "combat.ws");
        assert_eq!(function_name("Functions/a.ws"), "a.ws");
        assert_eq!(
            function_name("content\\precompiled.rsblob"),
            "content\\precompiled.rsblob"
        );

        // Multiple related paths render as an indented list under the same
        // heading paragraph. Two symbols produce two related paths for the
        // same link group.
        let bundle = bundle_file("content\\x.bundle", &["modA", "modB"]);
        let symbol_one = symbol_file(
            "Functions\\combat.ws",
            &[
                ScriptSymbolKind::CLASS_FUNCTION,
                ScriptSymbolKind::WRAPPED_FUNCTION,
            ],
        );
        let symbol_two = symbol_file(
            "Functions\\magic.ws",
            &[
                ScriptSymbolKind::CLASS_FUNCTION,
                ScriptSymbolKind::WRAPPED_FUNCTION,
            ],
        );
        let settings = vec![setting("modA", 0, true), setting("modB", 1, true)];

        let tooltips =
            PriorityTradeoffToolTips::build(&[&bundle, &symbol_one, &symbol_two], &settings, true);

        let loser = tooltips.describe(&bundle, &FileHash::new("modB"));
        assert!(loser.contains("allows these wrappers to run:"), "{loser}");
        assert!(loser.contains("    - combat.ws"), "{loser}");
        assert!(loser.contains("    - magic.ws"), "{loser}");
    }
}
