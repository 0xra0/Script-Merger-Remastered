//! Differential-validation harness for comparing the Rust engine with the C#
//! reference implementation.
//!
//! Build the C# reference first (`dotnet build -c Release`) and use
//! `scripts/diff-csharp-harness/Harness.cs` to produce reference outputs, then
//! run matching modes here:
//!
//! ```text
//! cargo run -p smr-engine --example diff_harness -- inventory-xml <in.xml> <out.xml>
//! cargo run -p smr-engine --example diff_harness -- discovery <modsDir> <configured> <inventory.xml>
//! cargo run -p smr-engine --example diff_harness -- baseline-entries <vanillaRoot>
//! cargo run -p smr-engine --example diff_harness -- script-source-selection <paths.txt> <out.json>
//! cargo run -p smr-engine --example diff_harness -- precompiled-conflicts <out.json>
//! cargo run -p smr-engine --example diff_harness -- mod-file-conflicts <out.json>
//! cargo run -p smr-engine --example diff_harness -- enum-conflicts <out.json>
//! cargo run -p smr-engine --example diff_harness -- category-metadata <out.json>
//! cargo run -p smr-engine --example diff_harness -- xml-equipment-variants <out.json>
//! cargo run -p smr-engine --example diff_harness -- xml-definition-order-diagnostics <out.json>
//! cargo run -p smr-engine --example diff_harness -- xml-override-policy <out.json>
//! cargo run -p smr-engine --example diff_harness -- xml-override-reader <out.json>
//! cargo run -p smr-engine --example diff_harness -- xml-override-aggregation <out.json>
//! cargo run -p smr-engine --example diff_harness -- xml-override-tooltips <out.json>
//! cargo run -p smr-engine --example diff_harness -- remastered-bundle <304.bundle> <320.bundle> <output-root> <out.json>
//! cargo run -p smr-engine --example diff_harness -- bundle-listing-cache <bundle> <cache-dir> <cache-entry.json>
//! cargo run -p smr-engine --example diff_harness -- mod-file-paths <out.json>
//! cargo run -p smr-engine --example diff_harness -- mod-file-resolution <root> <out.json>
//! cargo run -p smr-engine --example diff_harness -- symbol-cache <sourcePath> <cacheDir> <entry.json>
//! cargo run -p smr-engine --example diff_harness -- rsblob-symbols <sourcePath> <index.json>
//! cargo run -p smr-engine --example diff_harness -- witcher-symbols <sourcePath> <index.json>
//! ```
//!
//! Each mode prints one SHA-256 per line (or one relative path per line for
//! `discovery`) so outputs can be compared with the C# harness byte-for-byte.

// The harness mirrors the C# entry points, whose parameter lists are wide.
#![allow(clippy::too_many_arguments)]
use sha2::{Digest, Sha256};
use smr_engine::{
    analyze_mod_file_conflicts, analyze_precompiled_conflicts, build_enum_conflict_report,
    calculate_enum_additions as added_members, category_uses_dlc_runtime_order,
    describe_vanilla_baseline, describe_xml_override_conflict, describe_xml_override_source,
    enum_conflict_sources, extract_remastered_bundle_resource, find_unregistered_merge_outputs,
    get_mod_name_from_path, has_enum_conflict_report, is_bundle, is_precompiled_script_symbol,
    is_rs_blob, is_script, is_text_file, is_xml, list_remastered_bundle_paths, merge_hash_file,
    mod_file_bundle_name, mod_file_category, mod_file_category_for_path, mod_file_contains_mod,
    read_remastered_bundle_index, read_remastered_bundle_resources, read_xml_override_bundle,
    resolve_mod_file_path, resolve_vanilla_file_path, resolve_xml_override_policy,
    resolve_xml_variant_competitions, select_loose_script_inputs, xml_equipment_variants_compete,
    xml_item_categories, xml_item_key, BlobModLoadSetting, CategoryId, EnumAddition,
    EnumConflictFile, EnumConflictSource, MergeInputFile, MergeInventorySnapshot,
    ModFileConflictInput, ModFileConflictSource, ModFilePathContext, ModFileResolutionError,
    ModFileSource, PrecompiledConflictSource, RsBlobEnumDefinition, RsBlobEnumMember,
    RsBlobSymbolCache, RsBlobSymbolReader, ScopedScriptMember, ScriptSemanticSymbol,
    ScriptSymbolKind, VanillaBaseline, WitcherScriptSymbolReadOptions, WitcherScriptSymbolReader,
    XmlDefinitionOrderInput, XmlDefinitionOrderLoadSetting, XmlDefinitionOrderSource,
    XmlDefinitionOrderTooltipInfo, XmlEquipmentRule, XmlEquipmentVariants, XmlOverrideDefinition,
    XmlOverrideDefinitionKey, XmlOverrideSource, XmlOverrideTooltipFile, XmlOverrideTooltipInfo,
    XmlOverrideTooltipSource, XmlParameterMap, XmlVariantCompetition, XmlVariantInteraction,
};
use std::path::{Path, PathBuf};

fn sha256(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut text = String::with_capacity(digest.len() * 2);
    for byte in digest {
        text.push_str(&format!("{byte:02X}"));
    }
    text
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).map(String::as_str).unwrap_or_default();
    match mode {
        "inventory-xml" => {
            let bytes = std::fs::read(&args[2]).expect("read inventory");
            let snapshot = MergeInventorySnapshot::from_xml(&bytes).expect("parse inventory");
            let serialized = snapshot.to_xml().expect("serialize inventory");
            std::fs::write(&args[3], &serialized).expect("write inventory");
            println!("{}", sha256(&serialized));
        }
        "discovery" => {
            let mods = Path::new(&args[2]);
            let inventory = MergeInventorySnapshot::read(Path::new(&args[4]));
            let found = find_unregistered_merge_outputs(mods, &args[3], &inventory, None)
                .expect("discovery");
            for output in found {
                let relative = output.path.strip_prefix(mods).expect("relative path");
                println!("{}", relative.to_string_lossy().replace('\\', "/"));
            }
        }
        "mod-file-paths" => {
            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct SuffixView {
                path: String,
                is_script: bool,
                is_xml: bool,
                is_bundle: bool,
                is_rs_blob: bool,
                is_text_file: bool,
            }

            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct SymbolView {
                path: String,
                is_precompiled_script_symbol: bool,
            }

            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct ModNameView {
                path: String,
                name: String,
            }

            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct Output {
                suffixes: Vec<SuffixView>,
                symbols: Vec<SymbolView>,
                mod_names: Vec<ModNameView>,
            }

            let suffix_paths = [
                "Scripts\\PLAYER.WS",
                "content.XML",
                "bundles\\base.BUNDLE",
                "content\\PRECOMPILED.RSBLOB",
                "player.ws.bak",
                "data.json",
            ];
            let suffixes = suffix_paths
                .into_iter()
                .map(|path| SuffixView {
                    path: path.to_owned(),
                    is_script: is_script(path),
                    is_xml: is_xml(path),
                    is_bundle: is_bundle(path),
                    is_rs_blob: is_rs_blob(path),
                    is_text_file: is_text_file(path),
                })
                .collect();

            let symbol_paths = [
                "Enums\\EArmor",
                "Fields\\CActor\\m_health",
                "Defaults\\CActor",
                "Types\\CActor",
                "Functions\\CActor::Update",
                "Other\\EArmor",
            ];
            let symbols = symbol_paths
                .into_iter()
                .map(|path| SymbolView {
                    path: path.to_owned(),
                    is_precompiled_script_symbol: is_precompiled_script_symbol(path),
                })
                .collect();

            let mods_directory = r"C:\Games\Mods";
            let mod_paths = [
                r"C:\Games\Mods\modA\content\scripts\player.ws",
                r"c:\games\mods\MoD-B\content\scripts\player.ws",
                r"D:\Other\modC\file.ws",
                r"C:\Games\ModsBackup\modX\file.ws",
                r"C:\Users\élodie\Mods\modD\file.ws",
            ];
            let unicode_mods_directory = r"C:\Users\Élodie\Mods";
            let mod_names = mod_paths
                .into_iter()
                .map(|path| {
                    let mods = if path.contains("élodie") {
                        unicode_mods_directory
                    } else {
                        mods_directory
                    };
                    ModNameView {
                        path: path.to_owned(),
                        name: get_mod_name_from_path(path, mods).expect("extract mod name"),
                    }
                })
                .collect();

            let output = Output {
                suffixes,
                symbols,
                mod_names,
            };
            // System.Text.Json escapes non-ASCII and HTML-sensitive characters
            // by default; match that byte-for-byte.
            let json = escape_dotnet_json(
                &serde_json::to_string(&output).expect("serialize ModFile path helpers"),
            );
            std::fs::write(&args[2], &json).expect("write ModFile path helpers");
            println!("{}", sha256(json.as_bytes()));
        }
        "mod-file-resolution" => {
            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct Categories {
                script: i32,
                xml: i32,
                flat: i32,
                bundle_text: i32,
                bundle_binary: i32,
                #[serde(rename = "Override")]
                override_category: i32,
                is_bundle_content: bool,
            }

            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct SourceLookup {
                contains: bool,
                specific_bundle: Option<String>,
                fallback_bundle: Option<String>,
            }

            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct ModPaths {
                default_script: String,
                external_script: String,
                direct_source: String,
                xml: String,
                flat: String,
                source_bundle: String,
                fallback_bundle: String,
                missing_bundle_error: String,
                unsupported_category_error: String,
            }

            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct VanillaPaths {
                precompiled: String,
                script: String,
                dlc_script: String,
                missing_script: String,
                xml: String,
                unsupported_category_error: String,
            }

            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct Output {
                categories: Categories,
                source_lookup: SourceLookup,
                mod_paths: ModPaths,
                vanilla_paths: VanillaPaths,
            }

            let root = PathBuf::from(&args[2]);
            std::fs::create_dir_all(&root).expect("create ModFile resolution root");
            let game = root.join("game");
            let mods = root.join("mods");
            let scripts = game.join("content/content0/scripts");
            std::fs::create_dir_all(&scripts).expect("create vanilla scripts");
            std::fs::create_dir_all(&mods).expect("create mods root");
            std::fs::write(scripts.join("player.ws"), "vanilla").expect("write base script");
            let dlc_file = game.join("DLC/DLC1/content/scripts/dlc-only.ws");
            std::fs::create_dir_all(dlc_file.parent().expect("DLC parent"))
                .expect("create DLC scripts");
            std::fs::write(&dlc_file, "dlc").expect("write DLC script");

            let context = ModFilePathContext::new(
                game.to_string_lossy(),
                mods.to_string_lossy(),
                scripts.to_string_lossy(),
            );
            let source = |name: &str| ModFileSource {
                name: name.to_owned(),
                ..ModFileSource::default()
            };
            let category_order = |id| smr_engine::mod_file_category(id).order_index();

            let script_category = mod_file_category_for_path("player.ws", None, None);
            let xml_category = mod_file_category_for_path("items.xml", None, None);
            let flat_category = mod_file_category_for_path("readme.json", None, None);
            let bundle_text_category =
                mod_file_category_for_path("dialogue.csv", Some("base.bundle"), None);
            let bundle_binary_category =
                mod_file_category_for_path("texture.dds", Some("base.bundle"), None);
            let override_category =
                mod_file_category_for_path("player.ws", None, Some(CategoryId::PrecompiledScript));

            let mut source_bundle_source = source("ModAlpha");
            source_bundle_source.bundle_name = Some("source.bundle".to_owned());
            let source_bundle_sources = vec![source_bundle_source.clone()];

            let default_script_sources = vec![source("ModAlpha")];
            let default_script = resolve_mod_file_path(
                CategoryId::Script,
                "player.ws",
                None,
                "ModAlpha",
                &default_script_sources,
                &context,
            )
            .expect("default mod script path");

            let mut external_source = source("ModAlpha");
            external_source.source_directory =
                Some(root.join("external").to_string_lossy().into_owned());
            let external_script = resolve_mod_file_path(
                CategoryId::Script,
                "player.ws",
                None,
                "ModAlpha",
                &[external_source],
                &context,
            )
            .expect("external mod script path");

            let mut direct_source_value = source("ModAlpha");
            direct_source_value.source_file_path =
                Some(root.join("direct.bundle").to_string_lossy().into_owned());
            let direct_source = resolve_mod_file_path(
                CategoryId::PrecompiledScript,
                "anything.bin",
                None,
                "ModAlpha",
                &[direct_source_value],
                &context,
            )
            .expect("direct source path");

            let xml = resolve_mod_file_path(
                CategoryId::Xml,
                "definitions/items.xml",
                None,
                "ModAlpha",
                &[],
                &context,
            )
            .expect("XML source path");
            let flat = resolve_mod_file_path(
                CategoryId::FlatNotMergeable,
                "readme.json",
                None,
                "ModAlpha",
                &[],
                &context,
            )
            .expect("flat source path");
            let source_bundle = resolve_mod_file_path(
                CategoryId::BundleText,
                "dialogue.csv",
                Some("file.bundle"),
                "ModAlpha",
                &source_bundle_sources,
                &context,
            )
            .expect("source-specific bundle path");
            let fallback_bundle = resolve_mod_file_path(
                CategoryId::BundleNotMergeable,
                "texture.dds",
                Some("fallback.bundle"),
                "ModAlpha",
                &[],
                &context,
            )
            .expect("file-level bundle path");
            let missing_bundle_error = match resolve_mod_file_path(
                CategoryId::BundleText,
                "dialogue.csv",
                None,
                "ModAlpha",
                &[],
                &context,
            ) {
                Err(ModFileResolutionError::MissingBundleName { .. }) => {
                    "InvalidOperationException".to_owned()
                }
                Err(_) => "OtherError".to_owned(),
                Ok(_) => "NoError".to_owned(),
            };
            let unsupported_category_error = match resolve_mod_file_path(
                CategoryId::PrecompiledScript,
                "Enums/EArmor",
                None,
                "ModAlpha",
                &[],
                &context,
            ) {
                Err(ModFileResolutionError::UnsupportedModCategory(_)) => {
                    "NotImplementedException".to_owned()
                }
                Err(_) => "OtherError".to_owned(),
                Ok(_) => "NoError".to_owned(),
            };

            let compiled_path = root
                .join("compiled/precompiled.rsblob")
                .to_string_lossy()
                .into_owned();
            let precompiled = resolve_vanilla_file_path(
                CategoryId::PrecompiledScript,
                "Enums/EArmor",
                Some(&compiled_path),
                &context,
                |_| false,
                |_, _| None,
            )
            .expect("precompiled vanilla path");
            let script = resolve_vanilla_file_path(
                CategoryId::Script,
                "player.ws",
                None,
                &context,
                |path| Path::new(path).is_file(),
                |game_root, relative| {
                    let candidate = Path::new(game_root).join("DLC/DLC1").join(relative);
                    candidate
                        .is_file()
                        .then(|| candidate.to_string_lossy().into_owned())
                },
            )
            .expect("base vanilla script path");
            let dlc_script = resolve_vanilla_file_path(
                CategoryId::Script,
                "dlc-only.ws",
                None,
                &context,
                |path| Path::new(path).is_file(),
                |game_root, relative| {
                    let candidate = Path::new(game_root).join("DLC/DLC1").join(relative);
                    candidate
                        .is_file()
                        .then(|| candidate.to_string_lossy().into_owned())
                },
            )
            .expect("DLC vanilla script path");
            let missing_script = resolve_vanilla_file_path(
                CategoryId::Script,
                "missing.ws",
                None,
                &context,
                |path| Path::new(path).is_file(),
                |game_root, relative| {
                    let candidate = Path::new(game_root).join("DLC/DLC1").join(relative);
                    candidate
                        .is_file()
                        .then(|| candidate.to_string_lossy().into_owned())
                },
            )
            .expect("missing vanilla script fallback");
            let xml_vanilla = resolve_vanilla_file_path(
                CategoryId::Xml,
                "definitions/items.xml",
                None,
                &context,
                |_| false,
                |_, _| None,
            )
            .expect("vanilla XML path");
            let unsupported_vanilla_error = match resolve_vanilla_file_path(
                CategoryId::BundleText,
                "dialogue.csv",
                None,
                &context,
                |_| false,
                |_, _| None,
            ) {
                Err(ModFileResolutionError::UnsupportedVanillaCategory(_)) => {
                    "Exception".to_owned()
                }
                Err(_) => "OtherError".to_owned(),
                Ok(_) => "NoError".to_owned(),
            };

            let output = Output {
                categories: Categories {
                    script: category_order(script_category),
                    xml: category_order(xml_category),
                    flat: category_order(flat_category),
                    bundle_text: category_order(bundle_text_category),
                    bundle_binary: category_order(bundle_binary_category),
                    override_category: category_order(override_category),
                    is_bundle_content: smr_engine::mod_file_is_bundle_content(Some("base.bundle")),
                },
                source_lookup: SourceLookup {
                    contains: mod_file_contains_mod(&source_bundle_sources, "modalpha"),
                    specific_bundle: mod_file_bundle_name(
                        &source_bundle_sources,
                        Some("file.bundle"),
                        "MODALPHA",
                    ),
                    fallback_bundle: mod_file_bundle_name(&[], Some("fallback.bundle"), "ModAlpha"),
                },
                mod_paths: ModPaths {
                    default_script,
                    external_script,
                    direct_source,
                    xml,
                    flat,
                    source_bundle,
                    fallback_bundle,
                    missing_bundle_error,
                    unsupported_category_error,
                },
                vanilla_paths: VanillaPaths {
                    precompiled,
                    script,
                    dlc_script,
                    missing_script,
                    xml: xml_vanilla,
                    unsupported_category_error: unsupported_vanilla_error,
                },
            };
            let bytes = escape_dotnet_json(
                &serde_json::to_string(&output).expect("serialize ModFile path resolution"),
            )
            .into_bytes();
            std::fs::write(&args[3], &bytes).expect("write ModFile resolution");
            println!("{}", sha256(&bytes));
        }
        "category-metadata" => {
            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct CategoryView {
                id: String,
                order_index: i32,
                display_name: String,
                tool_tip_text: String,
                is_supported: bool,
                is_bundled: bool,
                uses_dlc_runtime_order: bool,
            }

            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct Output {
                categories: Vec<CategoryView>,
            }

            let categories = CategoryId::ALL
                .into_iter()
                .map(|id| {
                    let category = mod_file_category(id);
                    CategoryView {
                        id: id.as_str().to_owned(),
                        order_index: category.order_index(),
                        display_name: category.display_name().to_owned(),
                        tool_tip_text: category.tool_tip_text().to_owned(),
                        is_supported: category.is_supported(),
                        is_bundled: category.is_bundled(),
                        uses_dlc_runtime_order: category_uses_dlc_runtime_order(category),
                    }
                })
                .collect();
            let output = Output { categories };
            let bytes = escape_dotnet_json(
                &serde_json::to_string(&output).expect("serialize file-index categories"),
            )
            .into_bytes();
            std::fs::write(&args[2], &bytes).expect("write file-index categories");
            println!("{}", sha256(&bytes));
        }
        "xml-equipment-variants" => {
            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct CategoryView {
                key: String,
                value: Option<String>,
            }

            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct CompetitionView {
                same_items: Option<bool>,
                armor_and_mask: Option<bool>,
                same_single_slot: Option<bool>,
                unknown: Option<bool>,
                same_template: Option<bool>,
                shadowed_rule: Option<bool>,
            }

            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct Output {
                item_key: String,
                categories: Vec<CategoryView>,
                competition: CompetitionView,
            }

            fn definition(item: &str, mode: &str, pairs: &[(&str, &str)]) -> XmlOverrideDefinition {
                let key = XmlOverrideDefinitionKey {
                    context: "Normal".to_owned(),
                    container: "items".to_owned(),
                    definition_type: "item".to_owned(),
                    identity: item.to_owned(),
                };
                XmlOverrideDefinition::new(
                    key,
                    mode,
                    XmlParameterMap::from_pairs(pairs.iter().copied()),
                )
            }

            fn rule(template: &str, items: &[&str]) -> XmlEquipmentRule {
                XmlEquipmentRule {
                    equip_template: template.to_owned(),
                    items: items.iter().map(|value| (*value).to_owned()).collect(),
                }
            }

            fn variants(rules: Vec<XmlEquipmentRule>) -> XmlEquipmentVariants {
                XmlEquipmentVariants { rules }
            }

            let mut vanilla = smr_engine::XmlItemCategories::new();
            for (item, category) in [
                ("wolf", "armor"),
                ("armorA", "armor"),
                ("maskA", "mask"),
                ("glovesA", "gloves"),
                ("glovesB", "gloves"),
            ] {
                vanilla.insert(xml_item_key("Normal", item), category);
            }

            let definitions = vec![
                definition(
                    "helmet",
                    "",
                    &[("@category", "armor"), ("@equip_slot", "head")],
                ),
                definition(
                    "faceMask",
                    "",
                    &[("@category", "mask"), ("@equip_slot", "head")],
                ),
                definition("replacement", "replace", &[]),
                definition("wolf", "extend", &[("@category", "gloves")]),
            ];
            let categories = xml_item_categories(&definitions, Some(&vanilla));
            let category_keys = [
                "helmet",
                "faceMask",
                "replacement",
                "wolf",
                "armorA",
                "maskA",
                "glovesA",
                "glovesB",
            ];
            let category_snapshot = category_keys
                .iter()
                .map(|item| {
                    let key = xml_item_key("Normal", item);
                    CategoryView {
                        value: categories.get(&key).map(str::to_owned),
                        key: (*item).to_owned(),
                    }
                })
                .collect();

            let compete = |left: XmlEquipmentVariants, right: XmlEquipmentVariants| {
                xml_equipment_variants_compete(&left, &right, "Normal", &categories)
            };
            let competition = CompetitionView {
                same_items: compete(
                    variants(vec![rule("left", &["wolf"])]),
                    variants(vec![rule("right", &["WOLF"])]),
                ),
                armor_and_mask: compete(
                    variants(vec![rule("left", &["armorA"])]),
                    variants(vec![rule("right", &["maskA"])]),
                ),
                same_single_slot: compete(
                    variants(vec![rule("left", &["glovesA"])]),
                    variants(vec![rule("right", &["glovesB"])]),
                ),
                unknown: compete(
                    variants(vec![rule("left", &["mysteryA"])]),
                    variants(vec![rule("right", &["mysteryB"])]),
                ),
                same_template: compete(
                    variants(vec![rule("same", &["mysteryA"])]),
                    variants(vec![rule("same", &["mysteryB"])]),
                ),
                shadowed_rule: compete(
                    variants(vec![
                        rule("old", &["armorA", "glovesA"]),
                        rule("new", &["armorA"]),
                    ]),
                    variants(vec![rule("right", &["glovesA"])]),
                ),
            };
            let output = Output {
                item_key: xml_item_key("Normal", "wolf").replace('\u{1f}', "|"),
                categories: category_snapshot,
                competition,
            };
            let bytes = escape_dotnet_json(
                &serde_json::to_string(&output).expect("serialize XML equipment analysis"),
            )
            .into_bytes();
            std::fs::write(&args[2], &bytes).expect("write XML equipment analysis");
            println!("{}", sha256(&bytes));
        }
        "xml-definition-order-diagnostics" => {
            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct InputSummary {
                identity: String,
                sources: Vec<String>,
                policies: Vec<String>,
            }

            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct Output {
                inputs: Vec<InputSummary>,
                wrong_order: Vec<String>,
                correct_order: Vec<String>,
                disabled_default: Vec<String>,
                disabled_extension: Vec<String>,
                unknown_state: Vec<String>,
                external_source: Vec<String>,
                duplicate_runtime_name: Vec<String>,
            }

            fn definition(
                identity: &str,
                mode: &str,
                mod_name: &str,
                dlc_name: &str,
                definition_type: &str,
                source_directory: Option<&str>,
            ) -> XmlOverrideDefinition {
                let key = XmlOverrideDefinitionKey {
                    context: "Normal".to_owned(),
                    container: "items".to_owned(),
                    definition_type: definition_type.to_owned(),
                    identity: identity.to_owned(),
                };
                let mut value = XmlOverrideDefinition::new(key, mode, XmlParameterMap::new());
                value.source = smr_engine::XmlOverrideSource {
                    mod_name: mod_name.to_owned(),
                    bundle_path: "base.bundle".to_owned(),
                    resource_path: "items.xml".to_owned(),
                    dlc_name: dlc_name.to_owned(),
                    source_directory: source_directory.map(str::to_owned),
                    origin: Some("test-origin".to_owned()),
                    mod_io_id: 42,
                };
                value
            }

            fn build_definitions(
                extension_dlc: &str,
                default_dlc: &str,
                extension_directory: Option<&str>,
            ) -> Vec<XmlOverrideDefinition> {
                let mut values = Vec::new();
                for identity in ["Sword", "Shield"] {
                    values.push(definition(
                        identity,
                        "extend",
                        "mod_Extension",
                        extension_dlc,
                        "item",
                        extension_directory,
                    ));
                    values.push(definition(
                        identity,
                        "default",
                        "mod_Default",
                        default_dlc,
                        "item",
                        None,
                    ));
                }
                values.push(definition(
                    "IgnoredThreeWay",
                    "extend",
                    "mod_A",
                    "dlc_a",
                    "item",
                    None,
                ));
                values.push(definition(
                    "IgnoredThreeWay",
                    "default",
                    "mod_B",
                    "dlc_b",
                    "item",
                    None,
                ));
                values.push(definition(
                    "IgnoredThreeWay",
                    "extend",
                    "mod_C",
                    "dlc_c",
                    "item",
                    None,
                ));
                values.push(definition(
                    "IgnoredDuplicate",
                    "extend",
                    "mod_A",
                    "dlc_a",
                    "item",
                    None,
                ));
                values.push(definition(
                    "IgnoredDuplicate",
                    "extend",
                    "mod_A",
                    "dlc_a",
                    "item",
                    None,
                ));
                values.push(definition(
                    "IgnoredDuplicate",
                    "default",
                    "mod_B",
                    "dlc_b",
                    "item",
                    None,
                ));
                values.push(definition(
                    "IgnoredType",
                    "extend",
                    "mod_A",
                    "dlc_a",
                    "item_extension",
                    None,
                ));
                values.push(definition(
                    "IgnoredType",
                    "default",
                    "mod_B",
                    "dlc_b",
                    "item_extension",
                    None,
                ));
                values.push(definition(
                    "IgnoredCase",
                    "Extend",
                    "mod_A",
                    "dlc_a",
                    "item",
                    None,
                ));
                values.push(definition(
                    "IgnoredCase",
                    "default",
                    "mod_B",
                    "dlc_b",
                    "item",
                    None,
                ));
                values
            }

            fn load_settings(
                entries: &[(&str, Option<bool>, bool, bool)],
            ) -> Vec<smr_engine::XmlDefinitionOrderLoadSetting> {
                entries
                    .iter()
                    .map(|(name, enabled, known, external)| {
                        let mut setting =
                            smr_engine::XmlDefinitionOrderLoadSetting::new(*name, *enabled);
                        setting.state_known = *known;
                        setting.is_external = *external;
                        setting
                    })
                    .collect()
            }

            let wrong_inputs = smr_engine::create_xml_definition_order_inputs(&build_definitions(
                "dlc_a", "dlc_z", None,
            ));
            let correct_inputs = smr_engine::create_xml_definition_order_inputs(
                &build_definitions("dlc_z", "dlc_a", None),
            );
            let disabled_default_inputs = smr_engine::create_xml_definition_order_inputs(
                &build_definitions("dlc_a", "dlc_z", None),
            );
            let unknown_inputs = smr_engine::create_xml_definition_order_inputs(
                &build_definitions("dlc_a", "dlc_z", None),
            );
            let external_inputs = smr_engine::create_xml_definition_order_inputs(
                &build_definitions("dlc_a", "dlc_z", Some("/external/mod")),
            );
            let duplicate_runtime_inputs = smr_engine::create_xml_definition_order_inputs(
                &build_definitions("same", "same", None),
            );

            let inputs = wrong_inputs
                .iter()
                .map(|file| {
                    let first = file.mods.first().expect("generated XML source");
                    InputSummary {
                        identity: first.xml_override_info.key.identity.clone(),
                        sources: file.mods.iter().map(|source| source.name.clone()).collect(),
                        policies: file
                            .mods
                            .iter()
                            .map(|source| source.xml_override_info.policies[0].clone())
                            .collect(),
                    }
                })
                .collect();

            let output = Output {
                inputs,
                wrong_order: smr_engine::format_xml_definition_order_diagnostics(
                    &wrong_inputs,
                    &[],
                ),
                correct_order: smr_engine::format_xml_definition_order_diagnostics(
                    &correct_inputs,
                    &[],
                ),
                disabled_default: smr_engine::format_xml_definition_order_diagnostics(
                    &disabled_default_inputs,
                    &load_settings(&[
                        ("mod_Extension", Some(true), true, false),
                        ("mod_Default", Some(false), true, false),
                    ]),
                ),
                disabled_extension: smr_engine::format_xml_definition_order_diagnostics(
                    &disabled_default_inputs,
                    &load_settings(&[
                        ("mod_Extension", Some(false), true, false),
                        ("mod_Default", Some(true), true, false),
                    ]),
                ),
                unknown_state: smr_engine::format_xml_definition_order_diagnostics(
                    &unknown_inputs,
                    &load_settings(&[
                        ("mod_Extension", Some(true), false, false),
                        ("mod_Default", Some(true), true, false),
                    ]),
                ),
                external_source: smr_engine::format_xml_definition_order_diagnostics(
                    &external_inputs,
                    &[],
                ),
                duplicate_runtime_name: smr_engine::format_xml_definition_order_diagnostics(
                    &duplicate_runtime_inputs,
                    &[],
                ),
            };
            let bytes = escape_dotnet_json(
                &serde_json::to_string(&output)
                    .expect("serialize XML definition-order diagnostics"),
            )
            .into_bytes();
            std::fs::write(&args[2], &bytes).expect("write XML definition-order diagnostics");
            println!("{}", sha256(&bytes));
        }
        "xml-override-policy" => {
            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct ResolutionView {
                resolved: bool,
                winner: Option<String>,
                outcome: String,
                default_source: Option<String>,
                extension_source: Option<String>,
            }
            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct PairView {
                left: String,
                right: String,
                winner: Option<String>,
                fixed_order: bool,
                interaction: String,
            }
            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct VariantView {
                result: ResolutionView,
                pairs: Vec<PairView>,
            }
            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct Output {
                runtime_order: ResolutionView,
                mixed_policy_good: ResolutionView,
                mixed_policy_bad: ResolutionView,
                disabled_default: ResolutionView,
                unknown_state: ResolutionView,
                external_tie: ResolutionView,
                equipment: VariantView,
                item_lists: VariantView,
                extension_over_item: VariantView,
            }
            fn source(
                name: &str,
                runtime: &str,
                policy: &str,
                vanilla: Option<bool>,
                variant_type: Option<&str>,
                source_directory: Option<&str>,
                parameter: &str,
                competitions: Option<Vec<XmlVariantCompetition>>,
            ) -> XmlDefinitionOrderSource {
                XmlDefinitionOrderSource {
                    name: name.to_owned(),
                    runtime_order_name: Some(runtime.to_owned()),
                    source_directory: source_directory.map(str::to_owned),
                    origin: None,
                    mod_io_id: 0,
                    xml_override_info: XmlDefinitionOrderTooltipInfo {
                        key: XmlOverrideDefinitionKey {
                            context: "Normal".to_owned(),
                            container: "items".to_owned(),
                            definition_type: "item".to_owned(),
                            identity: "sword".to_owned(),
                        },
                        parameter: parameter.to_owned(),
                        value: String::new(),
                        is_whole_definition_conflict: false,
                        policies: vec![policy.to_owned()],
                        has_vanilla_definition: vanilla,
                        definition_source_count: 0,
                        declaration_count: 1,
                        variant_definition_type: variant_type.map(str::to_owned),
                        variant_competitions: competitions,
                    },
                }
            }
            fn file(
                category: CategoryId,
                mods: Vec<XmlDefinitionOrderSource>,
            ) -> XmlDefinitionOrderInput {
                XmlDefinitionOrderInput {
                    relative_path: "Normal\\items\\item\\sword".to_owned(),
                    category,
                    mods,
                }
            }
            fn setting(
                name: &str,
                enabled: Option<bool>,
                known: bool,
                external: bool,
                priority: Option<i32>,
            ) -> XmlDefinitionOrderLoadSetting {
                XmlDefinitionOrderLoadSetting {
                    mod_name: name.to_owned(),
                    is_enabled: enabled,
                    priority,
                    is_external: external,
                    state_known: known,
                }
            }
            fn resolution(
                input: &XmlDefinitionOrderInput,
                settings: &[XmlDefinitionOrderLoadSetting],
            ) -> ResolutionView {
                let value = resolve_xml_override_policy(Some(input), settings);
                ResolutionView {
                    resolved: value.resolved,
                    winner: value.winner,
                    outcome: format!("{:?}", value.outcome),
                    default_source: value.default_source,
                    extension_source: value.extension_source,
                }
            }
            fn variant(
                input: &XmlDefinitionOrderInput,
                settings: &[XmlDefinitionOrderLoadSetting],
            ) -> VariantView {
                let result = resolution(input, settings);
                let pairs = resolve_xml_variant_competitions(Some(input), settings)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|pair| PairView {
                        left: pair.left,
                        right: pair.right,
                        winner: pair.winner,
                        fixed_order: pair.fixed_order,
                        interaction: format!("{:?}", pair.interaction),
                    })
                    .collect();
                VariantView { result, pairs }
            }

            let runtime = file(
                CategoryId::Xml,
                vec![
                    source("mod_A", "dlc_a", "", None, None, None, "@damage", None),
                    source("mod_Z", "dlc_z", "", None, None, None, "@damage", None),
                ],
            );
            let mixed_good = file(
                CategoryId::XmlDefinitionOverride,
                vec![
                    source(
                        "mod_Extension",
                        "dlc_z",
                        "extend",
                        Some(false),
                        None,
                        None,
                        "@damage",
                        None,
                    ),
                    source(
                        "mod_Default",
                        "dlc_a",
                        "default",
                        Some(false),
                        None,
                        None,
                        "@damage",
                        None,
                    ),
                ],
            );
            let mixed_bad = file(
                CategoryId::XmlDefinitionOverride,
                vec![
                    source(
                        "mod_Extension",
                        "dlc_a",
                        "extend",
                        Some(false),
                        None,
                        None,
                        "@damage",
                        None,
                    ),
                    source(
                        "mod_Default",
                        "dlc_z",
                        "default",
                        Some(false),
                        None,
                        None,
                        "@damage",
                        None,
                    ),
                ],
            );
            let disabled_default = mixed_bad.clone();
            let external_tie = file(
                CategoryId::Xml,
                vec![
                    source(
                        "mod_A",
                        "a",
                        "",
                        None,
                        None,
                        Some("/external/a"),
                        "@damage",
                        None,
                    ),
                    source(
                        "mod_B",
                        "b",
                        "",
                        None,
                        None,
                        Some("/external/b"),
                        "@damage",
                        None,
                    ),
                ],
            );
            let equipment = file(
                CategoryId::XmlDefinitionOverride,
                vec![
                    source(
                        "mod_A",
                        "dlc_a",
                        "extend",
                        Some(false),
                        Some("item_extension"),
                        None,
                        "variants",
                        Some(vec![XmlVariantCompetition {
                            left_mod: "mod_A".to_owned(),
                            right_mod: "mod_Z".to_owned(),
                            conditions_known: true,
                            interaction: XmlVariantInteraction::EquipmentRules,
                        }]),
                    ),
                    source(
                        "mod_Z",
                        "dlc_z",
                        "extend",
                        Some(false),
                        Some("item_extension"),
                        None,
                        "variants",
                        None,
                    ),
                ],
            );
            let item_lists = file(
                CategoryId::XmlDefinitionOverride,
                vec![
                    source(
                        "mod_ItemA",
                        "dlc_a",
                        "default",
                        Some(false),
                        Some("item"),
                        None,
                        "variants",
                        Some(vec![XmlVariantCompetition {
                            left_mod: "mod_ItemA".to_owned(),
                            right_mod: "mod_ItemZ".to_owned(),
                            conditions_known: true,
                            interaction: XmlVariantInteraction::ItemLists,
                        }]),
                    ),
                    source(
                        "mod_ItemZ",
                        "dlc_z",
                        "default",
                        Some(false),
                        Some("item"),
                        None,
                        "variants",
                        None,
                    ),
                ],
            );
            let extension_over_item = file(
                CategoryId::XmlDefinitionOverride,
                vec![
                    source(
                        "mod_Item",
                        "dlc_a",
                        "extend",
                        Some(false),
                        Some("item"),
                        None,
                        "variants",
                        Some(vec![XmlVariantCompetition {
                            left_mod: "mod_Item".to_owned(),
                            right_mod: "mod_Extension".to_owned(),
                            conditions_known: true,
                            interaction: XmlVariantInteraction::ExtensionOverItem,
                        }]),
                    ),
                    source(
                        "mod_Extension",
                        "dlc_z",
                        "extend",
                        Some(false),
                        Some("item_extension"),
                        None,
                        "variants",
                        None,
                    ),
                ],
            );

            let no_settings: Vec<XmlDefinitionOrderLoadSetting> = Vec::new();
            let disabled_settings = vec![
                setting("mod_Extension", Some(true), true, false, None),
                setting("mod_Default", Some(false), true, false, None),
            ];
            let unknown_settings = vec![
                setting("mod_Extension", Some(true), false, false, None),
                setting("mod_Default", Some(true), true, false, None),
            ];
            let external_settings = vec![
                setting("mod_A", Some(true), true, true, Some(10)),
                setting("mod_B", Some(true), true, true, Some(10)),
            ];
            let output = Output {
                runtime_order: resolution(&runtime, &no_settings),
                mixed_policy_good: resolution(&mixed_good, &no_settings),
                mixed_policy_bad: resolution(&mixed_bad, &no_settings),
                disabled_default: resolution(&disabled_default, &disabled_settings),
                unknown_state: resolution(&mixed_good, &unknown_settings),
                external_tie: resolution(&external_tie, &external_settings),
                equipment: variant(&equipment, &no_settings),
                item_lists: variant(&item_lists, &no_settings),
                extension_over_item: variant(&extension_over_item, &no_settings),
            };
            let bytes = escape_dotnet_json(
                &serde_json::to_string(&output).expect("serialize XML policy snapshot"),
            )
            .into_bytes();
            std::fs::write(&args[2], &bytes).expect("write XML policy snapshot");
            println!("{}", sha256(&bytes));
        }
        "xml-override-aggregation" => {
            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct RuleView {
                equip_template: String,
                items: Vec<String>,
            }
            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct SourceView {
                mod_name: String,
                resource_paths: Vec<String>,
                conflict_mode: String,
                conflict_modes: Vec<String>,
                value: String,
                declaration_count: usize,
                variant_definition_type: Option<String>,
                equipment_variants: Option<Vec<RuleView>>,
            }
            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct Output {
                variant_sources: Vec<SourceView>,
                quality_sources: Vec<SourceView>,
            }

            fn source(
                mod_name: &str,
                resource_path: &str,
                dlc_name: &str,
            ) -> smr_engine::XmlOverrideSource {
                smr_engine::XmlOverrideSource {
                    mod_name: mod_name.to_owned(),
                    bundle_path: "content\\bundles\\base.bundle".to_owned(),
                    resource_path: resource_path.to_owned(),
                    dlc_name: dlc_name.to_owned(),
                    source_directory: Some(mod_name.to_owned()),
                    origin: Some("batch-053".to_owned()),
                    mod_io_id: 0,
                }
            }

            let xml_a = r#"<redxml><definitions><items>
  <item_extension id="Sword" on_conflict="default"><quality>first</quality><variants><variant all="true" equip_template="armor"><item>human</item></variant></variants></item_extension>
  <item_extension id="Sword" on_conflict="extend"><quality>second</quality><variants><variant all="true" equip_template="gloves"><item>human</item></variant></variants></item_extension>
</items></definitions></redxml>"#;
            let xml_b = r#"<redxml><definitions><items>
  <item_extension id="Sword" on_conflict="extend"><quality>third</quality><variants><variant all="true" equip_template="boots"><item>human</item></variant></variants></item_extension>
</items></definitions></redxml>"#;
            let mut definitions = smr_engine::read_xml_override_definitions(
                xml_a.as_bytes(),
                &source("ModA", "dlc/dlc_a/content/items.xml", "dlc_a"),
            )
            .expect("parse ModA XML declarations");
            definitions.extend(
                smr_engine::read_xml_override_definitions(
                    xml_b.as_bytes(),
                    &source("ModB", "dlc/dlc_b/content/items.xml", "dlc_b"),
                )
                .expect("parse ModB XML declarations"),
            );
            let aggregated = smr_engine::aggregate_xml_override_sources(&definitions);
            let project = |parameter: &str| {
                aggregated
                    .iter()
                    .filter_map(|value| {
                        let parameter_value = value.parameters.get(parameter)?;
                        Some(SourceView {
                            mod_name: value.source.mod_name.clone(),
                            resource_paths: value.resource_paths.clone(),
                            conflict_mode: value.conflict_mode.clone(),
                            conflict_modes: value.conflict_modes.clone(),
                            value: parameter_value.to_owned(),
                            declaration_count: value.declaration_count,
                            variant_definition_type: value.variant_definition_type.clone(),
                            equipment_variants: value.equipment_variants.as_ref().map(|variants| {
                                variants
                                    .rules
                                    .iter()
                                    .map(|rule| RuleView {
                                        equip_template: rule.equip_template.clone(),
                                        items: rule.items.clone(),
                                    })
                                    .collect()
                            }),
                        })
                    })
                    .collect::<Vec<_>>()
            };
            let output = Output {
                variant_sources: project("variants"),
                quality_sources: project("quality"),
            };
            let bytes = escape_dotnet_json(
                &serde_json::to_string(&output).expect("serialize XML aggregation snapshot"),
            )
            .into_bytes();
            std::fs::write(&args[2], &bytes).expect("write XML aggregation snapshot");
            println!("{}", sha256(&bytes));
        }
        "xml-override-analysis" => {
            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct EquipmentRuleView {
                equip_template: String,
                items: Vec<String>,
            }
            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct SourceView {
                mod_name: String,
                resource_paths: Vec<String>,
                conflict_mode: String,
                conflict_modes: Vec<String>,
                value: String,
                declaration_count: usize,
                variant_definition_type: Option<String>,
                equipment_variants: Option<Vec<EquipmentRuleView>>,
            }
            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct CompetitionView {
                left_mod: String,
                right_mod: String,
                conditions_known: bool,
                interaction: String,
            }
            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct ConflictView {
                display_path: String,
                context: String,
                container: String,
                definition_type: String,
                identity: String,
                parameter: String,
                is_whole_definition_replacement: bool,
                sources: Vec<SourceView>,
                variant_competitions: Option<Vec<CompetitionView>>,
            }

            fn source(mod_name: &str, resource_path: &str) -> smr_engine::XmlOverrideSource {
                smr_engine::XmlOverrideSource {
                    mod_name: mod_name.to_owned(),
                    bundle_path: "content\\bundles\\base.bundle".to_owned(),
                    resource_path: resource_path.to_owned(),
                    dlc_name: format!("dlc_{}", mod_name.to_lowercase()),
                    source_directory: Some(format!("mods/{mod_name}")),
                    origin: Some("batch-054".to_owned()),
                    mod_io_id: 0,
                }
            }

            let xml_a = r#"<redxml><definitions>
  <items>
    <item id="Sword" category="armor" quality="iron" damage="1"><variants><variant all="true" equip_template="armor"><item>BodyA</item></variant></variants></item>
    <item id="Sword" on_conflict="extend" quality="silver"><variants><variant all="true" equip_template="armor"><item>BodyA</item></variant></variants></item>
    <item id="BodyA" category="armor" />
  </items>
  <abilities><ability id="Fire" power="1" /></abilities>
  <cards><card id="Gwent" rarity="common" /></cards>
</definitions></redxml>"#;
            let xml_b = r#"<redxml><definitions>
  <items>
    <item id="Sword" category="armor" quality="gold" damage="1"><variants><variant all="true" equip_template="armor"><item>BodyB</item></variant></variants></item>
    <item id="BodyB" category="armor" />
  </items>
  <abilities><ability id="Fire" on_conflict="replace" power="2" /></abilities>
  <cards><card id="Gwent" rarity="rare" /></cards>
</definitions></redxml>"#;
            let xml_c = r#"<redxml><definitions><items>
  <item_extension id="Sword" on_conflict="extend"><variants><variant all="true" equip_template="gloves"><item>BodyA</item></variant></variants></item_extension>
</items></definitions></redxml>"#;

            let mut definitions = smr_engine::read_xml_override_definitions(
                xml_a.as_bytes(),
                &source("ModA", "dlc/dlc_moda/content/items.xml"),
            )
            .expect("parse ModA XML declarations");
            definitions.extend(
                smr_engine::read_xml_override_definitions(
                    xml_b.as_bytes(),
                    &source("ModB", "dlc/dlc_modb/content/items.xml"),
                )
                .expect("parse ModB XML declarations"),
            );
            definitions.extend(
                smr_engine::read_xml_override_definitions(
                    xml_c.as_bytes(),
                    &source("ModC", "dlc/dlc_modc/content/items.xml"),
                )
                .expect("parse ModC XML declarations"),
            );

            let conflicts = smr_engine::analyze_xml_override_definitions(&definitions, None);
            let output: Vec<ConflictView> = conflicts
                .iter()
                .map(|conflict| ConflictView {
                    display_path: conflict.display_path(),
                    context: conflict.key.context.clone(),
                    container: conflict.key.container.clone(),
                    definition_type: conflict.key.definition_type.clone(),
                    identity: conflict.key.identity.clone(),
                    parameter: conflict.parameter.clone(),
                    is_whole_definition_replacement: conflict.is_whole_definition_replacement,
                    sources: conflict
                        .sources
                        .iter()
                        .map(|source| SourceView {
                            mod_name: source.source.mod_name.clone(),
                            resource_paths: source.resource_paths.clone(),
                            conflict_mode: source.conflict_mode.clone(),
                            conflict_modes: source.conflict_modes.clone(),
                            value: source.value.clone(),
                            declaration_count: source.declaration_count,
                            variant_definition_type: source.variant_definition_type.clone(),
                            equipment_variants: source.equipment_variants.as_ref().map(
                                |variants| {
                                    variants
                                        .rules
                                        .iter()
                                        .map(|rule| EquipmentRuleView {
                                            equip_template: rule.equip_template.clone(),
                                            items: rule.items.clone(),
                                        })
                                        .collect()
                                },
                            ),
                        })
                        .collect(),
                    variant_competitions: conflict.variant_competitions.as_ref().map(|pairs| {
                        pairs
                            .iter()
                            .map(|pair| CompetitionView {
                                left_mod: pair.left_mod.clone(),
                                right_mod: pair.right_mod.clone(),
                                conditions_known: pair.conditions_known,
                                interaction: match pair.interaction {
                                    smr_engine::XmlVariantInteraction::EquipmentRules => {
                                        "EquipmentRules"
                                    }
                                    smr_engine::XmlVariantInteraction::ItemLists => "ItemLists",
                                    smr_engine::XmlVariantInteraction::ExtensionOverItem => {
                                        "ExtensionOverItem"
                                    }
                                }
                                .to_owned(),
                            })
                            .collect()
                    }),
                })
                .collect();
            let bytes = escape_dotnet_json(
                &serde_json::to_string(&output).expect("serialize XML conflict-analysis snapshot"),
            )
            .into_bytes();
            std::fs::write(&args[2], &bytes).expect("write XML conflict-analysis snapshot");
            println!("{}", sha256(&bytes));
        }
        "remastered-bundle" => {
            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct EntryView {
                path: String,
                offset: i64,
                length: i32,
                packed_length: i32,
                crc: u32,
                codec: u32,
                flags: u32,
            }

            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct ResourceView {
                path: String,
                sha256: String,
            }

            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct DefinitionView {
                context: String,
                container: String,
                definition_type: String,
                identity: String,
                conflict_mode: String,
                resource_path: String,
                dlc_name: String,
            }

            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct Output {
                bundle304_paths: Vec<String>,
                bundle304_entries: Vec<EntryView>,
                bundle320_paths: Vec<String>,
                bundle320_entries: Vec<EntryView>,
                resources: Vec<ResourceView>,
                bundle_xml_definitions: Vec<DefinitionView>,
                extracted_relative_path: String,
                extracted_sha256: String,
            }

            let bundle304 = &args[2];
            let bundle320 = &args[3];
            let output_root = Path::new(&args[4]);
            let entries304 =
                read_remastered_bundle_index(bundle304).expect("read 304-byte bundle index");
            let entries320 =
                read_remastered_bundle_index(bundle320).expect("read 320-byte bundle index");
            let to_views = |entries: Vec<smr_engine::RemasteredBundleEntry>| {
                entries
                    .into_iter()
                    .map(|entry| EntryView {
                        path: entry.path,
                        offset: entry.offset,
                        length: entry.length,
                        packed_length: entry.packed_length,
                        crc: entry.crc,
                        codec: entry.codec,
                        flags: entry.flags,
                    })
                    .collect::<Vec<_>>()
            };
            let resources = read_remastered_bundle_resources(
                bundle304,
                [
                    "content/scripts/raw.ws",
                    "CONTENT\\xml\\ITEMS.XML",
                    "content\\scripts\\lz4-overlap.ws",
                    "content\\scripts\\lz4-extended.ws",
                ],
            )
            .expect("read bundle resources")
            .into_iter()
            .map(|resource| ResourceView {
                path: resource.path,
                sha256: sha256(&resource.content),
            })
            .collect();
            let source_template = XmlOverrideSource {
                mod_name: "modBundle".to_owned(),
                bundle_path: bundle304.to_owned(),
                resource_path: String::new(),
                dlc_name: "dlc_base".to_owned(),
                source_directory: None,
                origin: None,
                mod_io_id: 0,
            };
            let bundle_xml_definitions = read_xml_override_bundle(
                bundle304,
                [
                    "content/scripts/raw.ws",
                    "content/xml/items.xml",
                    "CONTENT\\XML\\ITEMS.XML",
                ],
                &source_template,
            )
            .expect("read XML definitions from bundle")
            .into_iter()
            .map(|definition| DefinitionView {
                context: definition.key.context,
                container: definition.key.container,
                definition_type: definition.key.definition_type,
                identity: definition.key.identity,
                conflict_mode: definition.conflict_mode,
                resource_path: definition.source.resource_path,
                dlc_name: definition.source.dlc_name,
            })
            .collect();
            let extracted = extract_remastered_bundle_resource(
                bundle304,
                "content/scripts/lz4-overlap.ws",
                output_root,
            )
            .expect("extract bundle resource");
            // The C# harness reports Windows-style resource paths.
            let relative = extracted
                .strip_prefix(output_root)
                .expect("extracted path is within output root")
                .to_string_lossy()
                .replace('/', "\\");
            let extracted_bytes = std::fs::read(&extracted).expect("read extracted resource");
            let output = Output {
                bundle304_paths: list_remastered_bundle_paths(bundle304)
                    .expect("list 304-byte bundle"),
                bundle304_entries: to_views(entries304),
                bundle320_paths: list_remastered_bundle_paths(bundle320)
                    .expect("list 320-byte bundle"),
                bundle320_entries: to_views(entries320),
                resources,
                bundle_xml_definitions,
                extracted_relative_path: relative,
                extracted_sha256: sha256(&extracted_bytes),
            };
            let bytes = serde_json::to_vec(&output).expect("serialize bundle differential output");
            std::fs::write(&args[5], &bytes).expect("write bundle differential output");
            println!("{}", sha256(&bytes));
        }
        "xml-override-tooltips" => {
            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct Output {
                runtime_order: String,
                whole_definition: String,
                parameter: String,
                hovered_source: String,
                variant_equipment: String,
                variant_item_lists: String,
                variant_extension_over_item: String,
                generic_source_fallback: String,
                generic_conflict_fallback: String,
            }

            fn info(
                definition_type: &str,
                parameter: &str,
                value: &str,
                whole: bool,
                policies: &[&str],
                equipment_variants: Option<XmlEquipmentVariants>,
                variant_competitions: Option<Vec<XmlVariantCompetition>>,
                variant_definition_type: Option<&str>,
            ) -> XmlOverrideTooltipInfo {
                XmlOverrideTooltipInfo {
                    key: XmlOverrideDefinitionKey {
                        context: "Normal".to_owned(),
                        container: "items".to_owned(),
                        definition_type: definition_type.to_owned(),
                        identity: "sword".to_owned(),
                    },
                    parameter: parameter.to_owned(),
                    value: value.to_owned(),
                    is_whole_definition_conflict: whole,
                    policies: policies.iter().map(|value| (*value).to_owned()).collect(),
                    equipment_variants,
                    declaration_count: 1,
                    has_vanilla_definition: Some(false),
                    definition_source_count: 2,
                    variant_competitions,
                    variant_definition_type: variant_definition_type.map(str::to_owned),
                }
            }
            fn source(
                name: &str,
                runtime: &str,
                info: Option<XmlOverrideTooltipInfo>,
            ) -> XmlOverrideTooltipSource {
                let mut source = XmlOverrideTooltipSource::new(name, info);
                source.runtime_order_name = Some(runtime.to_owned());
                source
            }
            fn file(sources: Vec<XmlOverrideTooltipSource>) -> XmlOverrideTooltipFile {
                XmlOverrideTooltipFile::new("Normal\\items\\item\\sword", sources)
            }
            fn competition(
                left: &str,
                right: &str,
                interaction: XmlVariantInteraction,
            ) -> XmlVariantCompetition {
                XmlVariantCompetition {
                    left_mod: left.to_owned(),
                    right_mod: right.to_owned(),
                    conditions_known: true,
                    interaction,
                }
            }
            fn equipment(template: &str) -> XmlEquipmentVariants {
                XmlEquipmentVariants {
                    rules: vec![XmlEquipmentRule {
                        equip_template: template.to_owned(),
                        items: vec!["Body".to_owned()],
                    }],
                }
            }

            let runtime_order = file(vec![
                source(
                    "RuntimeA",
                    "dlc_a",
                    Some(info(
                        "ability",
                        "power",
                        "1",
                        false,
                        &["default"],
                        None,
                        None,
                        None,
                    )),
                ),
                source(
                    "RuntimeB",
                    "dlc_z",
                    Some(info(
                        "ability",
                        "power",
                        "2",
                        false,
                        &["default"],
                        None,
                        None,
                        None,
                    )),
                ),
            ])
            .with_category(CategoryId::Xml);

            let whole = file(vec![
                source(
                    "WholeA",
                    "dlc_a",
                    Some(info(
                        "card",
                        "[replace]",
                        "whole",
                        true,
                        &["replace"],
                        None,
                        None,
                        None,
                    )),
                ),
                source(
                    "WholeB",
                    "dlc_z",
                    Some(info(
                        "card",
                        "[replace]",
                        "whole",
                        true,
                        &["default"],
                        None,
                        None,
                        None,
                    )),
                ),
            ]);

            let parameter = file(vec![
                source(
                    "DefaultMod",
                    "dlc_a",
                    Some(info(
                        "item",
                        "@damage",
                        "1\r\nfirst",
                        false,
                        &["default"],
                        None,
                        None,
                        None,
                    )),
                ),
                source(
                    "ExtendMod",
                    "dlc_z",
                    Some(info(
                        "item",
                        "@damage",
                        "2",
                        false,
                        &["extend"],
                        None,
                        None,
                        None,
                    )),
                ),
            ]);

            let equipment_pairs = vec![competition(
                "VariantA",
                "VariantB",
                XmlVariantInteraction::EquipmentRules,
            )];
            let variants = file(vec![
                source(
                    "VariantA",
                    "dlc_a",
                    Some(info(
                        "item",
                        "variants",
                        "A",
                        false,
                        &["extend"],
                        Some(equipment("armor")),
                        Some(equipment_pairs.clone()),
                        Some("item_extension"),
                    )),
                ),
                source(
                    "VariantB",
                    "dlc_z",
                    Some(info(
                        "item",
                        "variants",
                        "B",
                        false,
                        &["extend"],
                        Some(equipment("gloves")),
                        Some(equipment_pairs),
                        Some("item_extension"),
                    )),
                ),
            ]);

            let item_pairs = vec![competition(
                "ItemA",
                "ItemB",
                XmlVariantInteraction::ItemLists,
            )];
            let item_lists = file(vec![
                source(
                    "ItemA",
                    "dlc_a",
                    Some(info(
                        "item",
                        "variants",
                        "A",
                        false,
                        &["default"],
                        None,
                        Some(item_pairs.clone()),
                        Some("item"),
                    )),
                ),
                source(
                    "ItemB",
                    "dlc_z",
                    Some(info(
                        "item",
                        "variants",
                        "B",
                        false,
                        &["default"],
                        None,
                        Some(item_pairs),
                        Some("item"),
                    )),
                ),
            ]);

            let extension_pairs = vec![competition(
                "ItemMod",
                "ExtensionMod",
                XmlVariantInteraction::ExtensionOverItem,
            )];
            let mut item_info = info(
                "item",
                "variants",
                "item",
                false,
                &["default"],
                None,
                Some(extension_pairs.clone()),
                Some("item"),
            );
            item_info.has_vanilla_definition = Some(false);
            item_info.definition_source_count = 1;
            let mut extension_info = info(
                "item",
                "variants",
                "extension",
                false,
                &["extend"],
                None,
                Some(extension_pairs),
                Some("item_extension"),
            );
            extension_info.definition_source_count = 1;
            let extension_over_item = file(vec![
                source("ItemMod", "dlc_a", Some(item_info)),
                source("ExtensionMod", "dlc_z", Some(extension_info)),
            ]);

            let fallback_source = source("PlainSource", "PlainSource", None);
            let fallback_file = file(vec![fallback_source.clone()]);
            let output = Output {
                runtime_order: describe_xml_override_conflict(&runtime_order),
                whole_definition: describe_xml_override_conflict(&whole),
                parameter: describe_xml_override_conflict(&parameter),
                hovered_source: describe_xml_override_source(&parameter, 1),
                variant_equipment: describe_xml_override_conflict(&variants),
                variant_item_lists: describe_xml_override_conflict(&item_lists),
                variant_extension_over_item: describe_xml_override_conflict(&extension_over_item),
                generic_source_fallback: describe_xml_override_source(&fallback_file, 0),
                generic_conflict_fallback: describe_xml_override_conflict(&fallback_file),
            };
            let bytes = escape_dotnet_json(
                &serde_json::to_string(&output).expect("serialize XML tooltip snapshot"),
            )
            .into_bytes();
            std::fs::write(&args[2], &bytes).expect("write XML tooltip snapshot");
            println!("{}", sha256(&bytes));
        }
        "xml-override-reader" => {
            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct ParameterView {
                key: String,
                value: String,
            }
            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct RuleView {
                equip_template: String,
                items: Vec<String>,
            }
            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct DefinitionView {
                context: String,
                container: String,
                definition_type: String,
                identity: String,
                conflict_mode: String,
                parameters: Vec<ParameterView>,
                equipment_variants: Option<Vec<RuleView>>,
                source_mod_name: String,
                source_resource_path: String,
                source_dlc_name: String,
                declaration_order: Option<i32>,
            }
            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct Output {
                mounted_dlc_name: Option<String>,
                context: String,
                definitions: Vec<DefinitionView>,
            }

            let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<redxml>
  <definitions>
    <items>
      <item name="Sword" id="legacy-id" on_conflict=" EXTEND " quality="  Ｆｉｎｅ　Ｓｔｅｅｌ ﬁ " stackable="1" stackable="2">
        <Stats><B z="2" a="1">  x   y </B></Stats>
        <tags>steel, -quest, 'rare'</tags>
        <tags><tag name="legendary"/><tag name="-junk"/></tags>
        <stat>one</stat><stat>two</stat>
        <variants><variant all="true" equip_template="armor"><item>one</item><item>one</item><item>One</item></variant></variants>
      </item>
      <item_extension id="Sword" on_conflict="extend"><variants><variant all="true" equip_template="armor"><item>three</item></variant></variants></item_extension>
      <ability name="Ability" foo="bar"/>
      <unknown name="Ignored"/>
      <item name="" id="not-selected"/>
      <item index="  index-value  "/>
    </items>
    <cards><card id="Card"/></cards>
  </definitions>
</redxml>"#;
            let source = smr_engine::XmlOverrideSource {
                mod_name: "mod_Test".to_owned(),
                bundle_path: "content\\bundles\\base.bundle".to_owned(),
                resource_path: "dlc/dlc_test/content_plus/items.xml".to_owned(),
                dlc_name: "dlc_test".to_owned(),
                source_directory: Some("mod_Test".to_owned()),
                origin: Some("test-origin".to_owned()),
                mod_io_id: 123,
            };
            let definitions = smr_engine::read_xml_override_definitions(xml.as_bytes(), &source)
                .expect("parse XML override resource");
            let definitions = definitions
                .into_iter()
                .map(|definition| DefinitionView {
                    context: definition.key.context,
                    container: definition.key.container,
                    definition_type: definition.key.definition_type,
                    identity: definition.key.identity,
                    conflict_mode: definition.conflict_mode,
                    parameters: definition
                        .parameters
                        .iter()
                        .map(|(key, value)| ParameterView {
                            key: key.to_owned(),
                            value: value.to_owned(),
                        })
                        .collect(),
                    equipment_variants: definition.equipment_variants.map(|variants| {
                        variants
                            .rules
                            .into_iter()
                            .map(|rule| RuleView {
                                equip_template: rule.equip_template,
                                items: rule.items,
                            })
                            .collect()
                    }),
                    source_mod_name: definition.source.mod_name,
                    source_resource_path: definition.source.resource_path,
                    source_dlc_name: definition.source.dlc_name,
                    declaration_order: definition.declaration_order,
                })
                .collect();
            let output = Output {
                mounted_dlc_name: smr_engine::xml_mounted_dlc_name(&source.resource_path),
                context: smr_engine::xml_override_context(&source.resource_path),
                definitions,
            };
            let bytes = escape_dotnet_json(
                &serde_json::to_string(&output).expect("serialize XML override reader output"),
            )
            .into_bytes();
            std::fs::write(&args[2], &bytes).expect("write XML override reader output");
            println!("{}", sha256(&bytes));
        }
        "enum-conflicts" => {
            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct AdditionView {
                name: String,
                compiled_value: i32,
            }

            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct Output {
                added_members: Vec<AdditionView>,
                sources: Vec<String>,
                has_report: bool,
                report: Vec<String>,
            }

            let definition = RsBlobEnumDefinition {
                name: "EExample".to_owned(),
                members: vec![
                    RsBlobEnumMember {
                        name: "Existing".to_owned(),
                        value: 1,
                    },
                    RsBlobEnumMember {
                        name: "Explicit".to_owned(),
                        value: 4,
                    },
                    RsBlobEnumMember {
                        name: "AutoA".to_owned(),
                        value: i32::MAX,
                    },
                    RsBlobEnumMember {
                        name: "AutoB".to_owned(),
                        value: i32::MAX,
                    },
                ],
            };
            let baseline = std::collections::HashMap::from([
                ("Zero".to_owned(), 0),
                ("Existing".to_owned(), 1),
                ("Two".to_owned(), 2),
            ]);
            let added = added_members(&definition, &baseline).expect("calculate enum additions");
            let added_members = added
                .into_iter()
                .map(|addition| AdditionView {
                    name: addition.name,
                    compiled_value: addition.compiled_value,
                })
                .collect();

            let source = |name: &str, additions: Vec<EnumAddition>| EnumConflictSource {
                name: name.to_owned(),
                has_precompiled_script_definition: true,
                enum_additions: Some(additions),
            };
            let mut conflict_file = EnumConflictFile {
                relative_path: r"Enums\EArmorStyle".to_owned(),
                mods: vec![
                    source(
                        "modA",
                        vec![
                            EnumAddition {
                                name: "Light".into(),
                                compiled_value: 1,
                            },
                            EnumAddition {
                                name: "Medium".into(),
                                compiled_value: 2,
                            },
                        ],
                    ),
                    source(
                        "modB",
                        vec![EnumAddition {
                            name: "Heavy".into(),
                            compiled_value: 1,
                        }],
                    ),
                    source(
                        "modC",
                        vec![EnumAddition {
                            name: "Dark".into(),
                            compiled_value: 2,
                        }],
                    ),
                    source(
                        "modD",
                        vec![EnumAddition {
                            name: "Light".into(),
                            compiled_value: 1,
                        }],
                    ),
                    source(
                        "modDisabled",
                        vec![EnumAddition {
                            name: "Other".into(),
                            compiled_value: 1,
                        }],
                    ),
                ],
                current_load_order: None,
            };
            let settings = [BlobModLoadSetting {
                mod_name: "modDisabled".to_owned(),
                is_enabled: Some(false),
                priority: None,
                is_external: false,
                state_known: false,
            }];
            let selected_indices = enum_conflict_sources(&conflict_file, Some(&settings));
            let sources = selected_indices
                .iter()
                .map(|index| conflict_file.mods[*index].name.clone())
                .collect();

            conflict_file.mods.pop();
            let has_report = has_enum_conflict_report(&conflict_file);
            let report = build_enum_conflict_report(&[conflict_file]);
            let output = Output {
                added_members,
                sources,
                has_report,
                report,
            };
            let bytes = escape_dotnet_json(
                &serde_json::to_string(&output).expect("serialize enum conflict analysis"),
            )
            .into_bytes();
            std::fs::write(&args[2], &bytes).expect("write enum conflict analysis");
            println!("{}", sha256(&bytes));
        }
        "precompiled-conflicts" => {
            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct SourceDescription {
                name: String,
                description: Option<String>,
            }

            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct Output {
                sources: Vec<String>,
                conflict_sources: Vec<String>,
                enabled_sources: Vec<String>,
                blocked_loose_wrappers: Vec<String>,
                blocked_blob_wrappers: Vec<String>,
                compatible_blob_wrappers: Vec<String>,
                bypassed_loose_sources: Vec<String>,
                body_sources: Vec<String>,
                winning_body: Option<String>,
                has_wrapper_conflict: bool,
                has_multiple_compiled_sources: bool,
                description: String,
                source_descriptions: Vec<SourceDescription>,
            }

            let mut body = PrecompiledConflictSource::new("modBody");
            body.precompiled_script_kinds = ScriptSymbolKind::CLASS_FUNCTION;
            let mut loose_wrapper = PrecompiledConflictSource::new("modLoose");
            loose_wrapper.loose_script_kinds = ScriptSymbolKind::WRAPPED_FUNCTION;
            let mut blob_wrapper = PrecompiledConflictSource::new("modBlobWrapper");
            blob_wrapper.precompiled_script_kinds = ScriptSymbolKind::WRAPPED_FUNCTION;
            let mut compatible_wrapper = PrecompiledConflictSource::new("modCompatibleWrapper");
            compatible_wrapper.precompiled_script_kinds = ScriptSymbolKind::WRAPPED_FUNCTION;
            let mut loose_definition = PrecompiledConflictSource::new("modLooseDefinition");
            loose_definition.loose_script_kinds = ScriptSymbolKind::GLOBAL_FUNCTION;
            let sources = vec![
                body,
                loose_wrapper,
                blob_wrapper,
                compatible_wrapper,
                loose_definition,
            ];
            let settings = vec![
                BlobModLoadSetting {
                    mod_name: "modBody".into(),
                    is_enabled: Some(true),
                    priority: Some(1),
                    is_external: false,
                    state_known: true,
                },
                BlobModLoadSetting {
                    mod_name: "modLoose".into(),
                    is_enabled: Some(true),
                    priority: Some(2),
                    is_external: false,
                    state_known: true,
                },
                BlobModLoadSetting {
                    mod_name: "modBlobWrapper".into(),
                    is_enabled: Some(true),
                    priority: Some(3),
                    is_external: false,
                    state_known: true,
                },
                BlobModLoadSetting {
                    mod_name: "modCompatibleWrapper".into(),
                    is_enabled: Some(true),
                    priority: Some(0),
                    is_external: false,
                    state_known: true,
                },
                BlobModLoadSetting {
                    mod_name: "modLooseDefinition".into(),
                    is_enabled: Some(true),
                    priority: Some(4),
                    is_external: false,
                    state_known: true,
                },
            ];
            let analysis = analyze_precompiled_conflicts(&sources, &settings, true);
            let names = |indices: &[usize]| {
                indices
                    .iter()
                    .map(|index| analysis.sources[*index].name.clone())
                    .collect()
            };
            let output = Output {
                sources: analysis
                    .sources
                    .iter()
                    .map(|source| source.name.clone())
                    .collect(),
                conflict_sources: names(&analysis.conflict_sources),
                enabled_sources: names(&analysis.enabled_sources),
                blocked_loose_wrappers: names(&analysis.blocked_loose_wrappers),
                blocked_blob_wrappers: names(&analysis.blocked_blob_wrappers),
                compatible_blob_wrappers: names(&analysis.compatible_blob_wrappers),
                bypassed_loose_sources: names(&analysis.bypassed_loose_sources),
                body_sources: names(&analysis.body_sources),
                winning_body: analysis
                    .winning_body
                    .map(|index| analysis.sources[index].name.clone()),
                has_wrapper_conflict: analysis.has_wrapper_conflict(),
                has_multiple_compiled_sources: analysis.has_multiple_compiled_sources(),
                description: analysis.describe(),
                source_descriptions: analysis
                    .sources
                    .iter()
                    .enumerate()
                    .map(|(index, source)| SourceDescription {
                        name: source.name.clone(),
                        description: analysis.describe_source(index),
                    })
                    .collect(),
            };
            let bytes = escape_dotnet_json(
                &serde_json::to_string(&output).expect("serialize precompiled conflict analysis"),
            )
            .into_bytes();
            std::fs::write(&args[2], &bytes).expect("write precompiled conflict analysis");
            println!("{}", sha256(&bytes));
        }
        "mod-file-conflicts" => {
            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct Snapshot {
                has_conflict: bool,
                participating_sources: Vec<String>,
                display_sources: Vec<String>,
                is_scoped_member: bool,
                scoped_member_conflict: bool,
                has_precompiled_priority_conflict: bool,
                has_blob_loose_conflict: bool,
                has_blocked_loose_wrapper_conflict: bool,
                has_wrapper_conflict: bool,
                has_multiple_compiled_sources: bool,
            }

            #[derive(serde::Serialize)]
            #[serde(rename_all = "PascalCase")]
            struct Output {
                generic_filtered: Snapshot,
                generic_invalid: Snapshot,
                external_source_retained: Snapshot,
                precompiled_wrapper: Snapshot,
                scoped_member: Snapshot,
                enum_conflict: Snapshot,
            }

            fn setting(
                name: &str,
                enabled: Option<bool>,
                priority: Option<i32>,
                state_known: bool,
            ) -> BlobModLoadSetting {
                BlobModLoadSetting {
                    mod_name: name.to_owned(),
                    is_enabled: enabled,
                    priority,
                    is_external: false,
                    state_known,
                }
            }

            fn source(name: &str) -> ModFileConflictSource {
                ModFileConflictSource::new(name)
            }

            fn snapshot(input: &ModFileConflictInput) -> Snapshot {
                let result = analyze_mod_file_conflicts(input).expect("analyze ModFile conflicts");
                let names = |indices: &[usize]| -> Vec<String> {
                    indices
                        .iter()
                        .map(|index| input.mods[*index].name.clone())
                        .collect()
                };
                Snapshot {
                    has_conflict: result.has_conflict,
                    participating_sources: names(&result.participating_sources),
                    display_sources: names(&result.display_sources),
                    is_scoped_member: result.is_scoped_member,
                    scoped_member_conflict: result.scoped_member_conflict,
                    has_precompiled_priority_conflict: result.has_precompiled_priority_conflict,
                    has_blob_loose_conflict: result.has_blob_loose_conflict,
                    has_blocked_loose_wrapper_conflict: result.has_blocked_loose_wrapper_conflict,
                    has_wrapper_conflict: result.has_wrapper_conflict,
                    has_multiple_compiled_sources: result.has_multiple_compiled_sources,
                }
            }

            let generic_filtered = ModFileConflictInput {
                relative_path: "player.ws".to_owned(),
                category: CategoryId::Script,
                mods: vec![source("modA"), source("modB")],
                load_order: Some(vec![
                    setting("modA", Some(true), Some(1), true),
                    setting("modB", Some(false), Some(2), true),
                ]),
                load_order_valid: Some(true),
                xml_override_policy_suppresses_conflict: false,
                xml_has_no_active_variant_pair: false,
            };

            let generic_invalid = ModFileConflictInput {
                relative_path: "player.ws".to_owned(),
                category: CategoryId::Script,
                mods: vec![source("modA"), source("modB")],
                load_order: Some(vec![setting("modB", Some(false), Some(2), true)]),
                load_order_valid: Some(false),
                xml_override_policy_suppresses_conflict: false,
                xml_has_no_active_variant_pair: false,
            };

            let mut external = source("modExternal");
            external.is_external = true;
            let external_source = ModFileConflictInput {
                relative_path: "resource.bin".to_owned(),
                category: CategoryId::FlatNotMergeable,
                mods: vec![external, source("modLocal")],
                load_order: Some(vec![setting("modExternal", Some(false), Some(1), true)]),
                load_order_valid: Some(true),
                xml_override_policy_suppresses_conflict: false,
                xml_has_no_active_variant_pair: false,
            };

            let mut body = source("modBody");
            body.precompiled_script_kinds = ScriptSymbolKind::CLASS_FUNCTION;
            let mut loose_wrapper = source("modLoose");
            loose_wrapper.loose_script_kinds = ScriptSymbolKind::WRAPPED_FUNCTION;
            let mut blob_wrapper = source("modBlobWrapper");
            blob_wrapper.precompiled_script_kinds = ScriptSymbolKind::WRAPPED_FUNCTION;
            let mut compatible_wrapper = source("modCompatibleWrapper");
            compatible_wrapper.precompiled_script_kinds = ScriptSymbolKind::WRAPPED_FUNCTION;
            let mut loose_definition = source("modLooseDefinition");
            loose_definition.loose_script_kinds = ScriptSymbolKind::GLOBAL_FUNCTION;
            let precompiled_wrapper = ModFileConflictInput {
                relative_path: r"Functions\CActor\Tick".to_owned(),
                category: CategoryId::PrecompiledScript,
                mods: vec![
                    body,
                    loose_wrapper,
                    blob_wrapper,
                    compatible_wrapper,
                    loose_definition,
                ],
                load_order: Some(vec![
                    setting("modBody", Some(true), Some(1), true),
                    setting("modLoose", Some(true), Some(2), true),
                    setting("modBlobWrapper", Some(true), Some(3), true),
                    setting("modCompatibleWrapper", Some(true), Some(0), true),
                    setting("modLooseDefinition", Some(true), Some(4), true),
                ]),
                load_order_valid: Some(true),
                xml_override_policy_suppresses_conflict: false,
                xml_has_no_active_variant_pair: false,
            };

            let scoped_member = |flags: u32, annotation: bool| ScopedScriptMember {
                owner: "CActor".to_owned(),
                name: "health".to_owned(),
                type_name: "int".to_owned(),
                flags,
                binding: String::new(),
                value: String::new(),
                is_default: false,
                is_annotation: annotation,
            };
            let mut compiled = source("modCompiled");
            compiled.precompiled_script_kinds = ScriptSymbolKind::FIELD_DEFINITION;
            compiled.scoped_member = Some(scoped_member(0x40000, false));
            compiled.scoped_member_type = Some("int".to_owned());
            let mut loose = source("modLoose");
            loose.loose_script_kinds = ScriptSymbolKind::FIELD_DEFINITION;
            loose.scoped_member = Some(scoped_member(0x40001, false));
            loose.scoped_member_type = Some("int".to_owned());
            let mut vanilla = source("modVanillaEquivalent");
            vanilla.loose_script_kinds = ScriptSymbolKind::FIELD_DEFINITION;
            vanilla.is_loose_script_vanilla_equivalent = true;
            vanilla.scoped_member = Some(scoped_member(0x40000, false));
            vanilla.scoped_member_type = Some("int".to_owned());
            let scoped_member_input = ModFileConflictInput {
                relative_path: r"Fields\CActor\health".to_owned(),
                category: CategoryId::PrecompiledScript,
                mods: vec![compiled, loose, vanilla],
                load_order: None,
                load_order_valid: None,
                xml_override_policy_suppresses_conflict: false,
                xml_has_no_active_variant_pair: false,
            };

            let mut enum_a = source("modA");
            enum_a.precompiled_script_kinds = ScriptSymbolKind::ENUM_DEFINITION;
            enum_a.enum_additions = Some(vec![EnumAddition {
                name: "Light".to_owned(),
                compiled_value: 1,
            }]);
            let mut enum_b = source("modB");
            enum_b.precompiled_script_kinds = ScriptSymbolKind::ENUM_DEFINITION;
            enum_b.enum_additions = Some(vec![EnumAddition {
                name: "Heavy".to_owned(),
                compiled_value: 1,
            }]);
            let mut enum_disabled = source("modDisabled");
            enum_disabled.precompiled_script_kinds = ScriptSymbolKind::ENUM_DEFINITION;
            enum_disabled.enum_additions = Some(vec![EnumAddition {
                name: "Other".to_owned(),
                compiled_value: 1,
            }]);
            let enum_conflict = ModFileConflictInput {
                relative_path: r"Enums\EArmorStyle".to_owned(),
                category: CategoryId::PrecompiledScript,
                mods: vec![enum_a, enum_b, enum_disabled],
                load_order: Some(vec![setting("modDisabled", Some(false), None, false)]),
                load_order_valid: Some(true),
                xml_override_policy_suppresses_conflict: false,
                xml_has_no_active_variant_pair: false,
            };

            let output = Output {
                generic_filtered: snapshot(&generic_filtered),
                generic_invalid: snapshot(&generic_invalid),
                external_source_retained: snapshot(&external_source),
                precompiled_wrapper: snapshot(&precompiled_wrapper),
                scoped_member: snapshot(&scoped_member_input),
                enum_conflict: snapshot(&enum_conflict),
            };
            let bytes = escape_dotnet_json(
                &serde_json::to_string(&output).expect("serialize ModFile conflict analysis"),
            )
            .into_bytes();
            std::fs::write(&args[2], &bytes).expect("write ModFile conflict analysis");
            println!("{}", sha256(&bytes));
        }
        "script-source-selection" => {
            // args: newline-delimited input paths outputJsonPath
            let manifest = std::fs::read_to_string(&args[2]).expect("read path manifest");
            let paths: Vec<String> = manifest.lines().map(str::to_owned).collect();
            let selected = select_loose_script_inputs(&paths).expect("select script inputs");
            let bytes = escape_dotnet_json(
                &serde_json::to_string(&selected).expect("serialize selected script inputs"),
            )
            .into_bytes();
            std::fs::write(&args[3], &bytes).expect("write selected script inputs");
            println!("{}", sha256(&bytes));
        }
        "witcher-symbols" => {
            // args: sourcePath outputJsonPath
            let mut result = WitcherScriptSymbolReader::read(
                &args[2],
                WitcherScriptSymbolReadOptions {
                    include_members: true,
                    collect_declared_types: true,
                    collect_type_parents: true,
                },
            )
            .expect("read WitcherScript symbols");
            result.declared_types.sort_by(|left, right| {
                left.to_uppercase()
                    .encode_utf16()
                    .cmp(right.to_uppercase().encode_utf16())
            });
            result.type_parents.sort_by(|left, right| {
                left.0
                    .to_uppercase()
                    .encode_utf16()
                    .cmp(right.0.to_uppercase().encode_utf16())
            });
            let bytes = escape_dotnet_json(
                &serde_json::to_string(&result).expect("serialize WitcherScript symbol index"),
            )
            .into_bytes();
            std::fs::write(&args[3], &bytes).expect("write WitcherScript symbol index");
            println!("{}", sha256(&bytes));
        }
        "rsblob-symbols" => {
            // args: sourcePath outputJsonPath
            let index = RsBlobSymbolReader::read(&args[2]).expect("read rsblob symbols");
            let bytes =
                escape_dotnet_json(&serde_json::to_string(&index).expect("serialize symbol index"))
                    .into_bytes();
            std::fs::write(&args[3], &bytes).expect("write symbol index");
            println!("{}", sha256(&bytes));
        }
        "decompile" => {
            // args: blobPath referenceScriptsDir outputJsonPath
            let blob = Path::new(&args[2]);
            let references_directory = Path::new(&args[3]);
            let data = std::fs::read(blob).expect("read blob");

            let mut references: Vec<String> = Vec::new();
            let mut stack = vec![references_directory.to_path_buf()];
            while let Some(directory) = stack.pop() {
                let entries = std::fs::read_dir(&directory).expect("read reference directory");
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        stack.push(path);
                    } else if path
                        .extension()
                        .is_some_and(|extension| extension.eq_ignore_ascii_case("ws"))
                    {
                        references
                            .push(std::fs::read_to_string(&path).expect("read reference script"));
                    }
                }
            }
            references.sort_by(|left, right| left.encode_utf16().cmp(right.encode_utf16()));

            let recovered =
                wscompiler_core::recovery::BlobDecompiler::recover(&data, "diff-blob", &references)
                    .expect("recover");

            let mut json = String::from("{\"files\":[");
            for (index, file) in recovered.files.iter().enumerate() {
                if index != 0 {
                    json.push(',');
                }
                json.push_str("{\"path\":\"");
                json.push_str(&json_escape_dotnet(&file.path));
                json.push_str("\",\"text\":\"");
                json.push_str(&json_escape_dotnet(&file.text));
                json.push_str("\"}");
            }
            json.push_str("],\"issues\":[");
            for (index, issue) in recovered.issues.iter().enumerate() {
                if index != 0 {
                    json.push(',');
                }
                let requirement = match issue.requirement {
                    wscompiler_core::recovery::RecoveryRequirement::None => 0,
                    wscompiler_core::recovery::RecoveryRequirement::CompiledOutput => 1,
                    wscompiler_core::recovery::RecoveryRequirement::Unsupported => 2,
                };
                json.push_str("{\"symbol\":\"");
                json.push_str(&json_escape_dotnet(&issue.symbol));
                json.push_str(&format!("\",\"requirement\":{requirement},\"message\":\""));
                json.push_str(&json_escape_dotnet(&issue.message));
                json.push_str("\"}");
            }
            json.push_str("]}");

            let bytes = json.into_bytes();
            std::fs::write(Path::new(&args[4]), &bytes).expect("write decompile output");
            println!("{}", sha256(&bytes));
        }
        "bundle-listing-cache" => {
            // args: bundlePath cacheDirectory copiedCacheEntryPath
            let bundle = Path::new(&args[2]);
            let cache_directory = Path::new(&args[3]);
            let cache = smr_engine::BundleListingCache::new(cache_directory)
                .expect("create bundle listing cache");
            let first = cache
                .get_or_create(bundle, |_| -> Result<Vec<String>, String> {
                    Ok(vec![
                        r"scripts\fallback.ws".to_owned(),
                        r"content\items.xml".to_owned(),
                    ])
                })
                .expect("first bundle listing cache lookup");
            let second = cache
                .get_or_create(bundle, |_| -> Result<Vec<String>, String> {
                    Ok(vec![
                        r"scripts\fallback.ws".to_owned(),
                        r"content\items.xml".to_owned(),
                    ])
                })
                .expect("second bundle listing cache lookup");
            let entries: Vec<PathBuf> = std::fs::read_dir(cache_directory)
                .expect("read bundle cache directory")
                .filter_map(|entry| entry.ok().map(|value| value.path()))
                .filter(|path| {
                    path.extension()
                        .is_some_and(|extension| extension == "json")
                })
                .collect();
            assert_eq!(entries.len(), 1, "expected exactly one bundle cache entry");
            std::fs::copy(&entries[0], Path::new(&args[4]))
                .expect("copy bundle listing cache entry");
            println!("{}", first.cache_hit);
            println!("{}", second.cache_hit);
            println!("{}", first.bundle_sha256);
        }
        "symbol-cache" => {
            // args: sourcePath cacheDirectory copiedCacheEntryPath
            let source = Path::new(&args[2]);
            let cache_directory = Path::new(&args[3]);
            std::fs::create_dir_all(cache_directory).expect("create cache directory");
            let cache = RsBlobSymbolCache::new(cache_directory).expect("create symbol cache");
            let member = ScopedScriptMember {
                owner: "Actor".to_owned(),
                name: "Health".to_owned(),
                type_name: "int".to_owned(),
                flags: 7,
                binding: String::new(),
                value: String::new(),
                is_default: false,
                is_annotation: false,
            };
            let result = cache
                .get_or_create(source, || {
                    Ok(vec![
                        ScriptSemanticSymbol {
                            key: "Fields\\Actor\\Health".to_owned(),
                            kind: ScriptSymbolKind::FIELD_DEFINITION,
                            member: Some(member.clone()),
                        },
                        ScriptSemanticSymbol::new(
                            "Functions\\Global\\Run",
                            ScriptSymbolKind::GLOBAL_FUNCTION,
                        ),
                    ])
                })
                .expect("read/write symbol cache");
            let entries: Vec<PathBuf> = std::fs::read_dir(cache_directory)
                .expect("read cache directory")
                .filter_map(|entry| entry.ok().map(|value| value.path()))
                .filter(|path| {
                    path.extension()
                        .is_some_and(|extension| extension == "json")
                })
                .collect();
            assert_eq!(entries.len(), 1, "expected exactly one symbol-cache entry");
            std::fs::copy(&entries[0], Path::new(&args[4])).expect("copy symbol-cache entry");
            println!("{}", result.cache_hit);
            println!("{}", result.source_sha256);
        }
        "baseline-entries" => {
            let root = Path::new(&args[2]);
            let mods = root.parent().expect("parent").join("mods");
            let inputs = collect_scripts(root);
            let baseline = describe_vanilla_baseline(root, &inputs, &mods)
                .expect("describe")
                .expect("baseline");
            let VanillaBaseline {
                count, fingerprint, ..
            } = baseline;
            println!("{count}");
            println!("{fingerprint}");
        }
        other => {
            eprintln!("unknown mode: {other}");
            std::process::exit(2);
        }
    }
}

/// Mirror the C# System.Text.Json default encoder applied to a serde-serialized
/// JSON document: serde's `\"` quote escapes become `\u0022` (the text was
/// serialized once, exactly like the C# reference), structural quotes stay
/// real, and the HTML-sensitive plus non-ASCII characters are escaped.
/// System.Text.Json's default encoder applied to a raw string: quotes become
/// `\u0022`, backslashes double, short control escapes stay short, and the
/// HTML-sensitive plus non-ASCII characters are `\uXXXX` uppercase escapes.
fn json_escape_dotnet(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for character in raw.chars() {
        match character {
            '"' => out.push_str("\\u0022"),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\'' => out.push_str("\\u0027"),
            '&' => out.push_str("\\u0026"),
            '+' => out.push_str("\\u002B"),
            '<' => out.push_str("\\u003C"),
            '>' => out.push_str("\\u003E"),
            '`' => out.push_str("\\u0060"),
            other if (other as u32) < 0x20 || (other as u32) >= 0x7F => {
                let mut units = [0u16; 2];
                for unit in other.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{unit:04X}"));
                }
            }
            other => out.push(other),
        }
    }
    out
}

fn escape_dotnet_json(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(character) = chars.next() {
        match character {
            '\\' => {
                // serde's own escapes: \" quotes become \u0022, \\ stays a
                // single escaped backslash, everything else passes through.
                match chars.next() {
                    Some('"') => escaped.push_str("\\u0022"),
                    Some(other) => {
                        escaped.push('\\');
                        escaped.push(other);
                    }
                    None => escaped.push('\\'),
                }
            }
            '\'' => escaped.push_str("\\u0027"),
            '&' => escaped.push_str("\\u0026"),
            '+' => escaped.push_str("\\u002B"),
            '<' => escaped.push_str("\\u003C"),
            '>' => escaped.push_str("\\u003E"),
            '`' => escaped.push_str("\\u0060"),
            character if (character as u32) >= 0x7F => {
                let mut units = [0u16; 2];
                for unit in character.encode_utf16(&mut units) {
                    escaped.push_str(&format!("\\u{unit:04X}"));
                }
            }
            character => escaped.push(character),
        }
    }
    escaped
}

fn collect_scripts(root: &Path) -> Vec<MergeInputFile> {
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    let mut inputs = Vec::new();
    while let Some(directory) = stack.pop() {
        for entry in std::fs::read_dir(&directory).expect("read dir") {
            let entry = entry.expect("entry");
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path
                .extension()
                .is_some_and(|value| value.eq_ignore_ascii_case("ws"))
            {
                let hash = merge_hash_file(&path).expect("hash");
                inputs.push(MergeInputFile::new(
                    path.to_string_lossy().into_owned(),
                    hash,
                ));
            }
        }
    }
    inputs
}
