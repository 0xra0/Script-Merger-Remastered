//! Adoption of ordinary loose-script merges into a compiled blob merge.
//!
//! This is a focused Rust port of
//! `WitcherScriptMerger.Engine/BlobMerging/BlobMergeAdoption.cs`.
//! `BlobMergeAdoptionContext` is the subset of `LoadedBlobMerge` consumed by
//! that component; the full live scanner/loaded-merge orchestration remains a
//! separate porting task.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Component, Path};

use crate::merge_build::{hash_file, safe_path, MergeBuildError, MergeInputFile};
use crate::merge_inventory::{InventoryMerge, InventoryMergeKind, MergeInventorySnapshot};
use crate::merge_plan::{item_key, MergeModule, MergePlan, PlannedFile};

/// The loaded-merge fields used by the C# adoption component.
///
/// Keeping this as a borrowed view avoids cloning the scanner's modules,
/// retained adoptions or output hashes while a selection is being planned.
pub struct BlobMergeAdoptionContext<'a> {
    pub loose_mod_name: &'a str,
    pub mods_directory: &'a Path,
    pub inventory_path: Option<&'a Path>,
    pub modules: &'a [MergeModule],
    pub retained_adoptions: &'a [InventoryMerge],
    pub previous_outputs: &'a HashMap<String, String>,
}

/// Ordinary inventory records and file guards temporarily adopted by a blob merge.
///
/// This value is immutable-by-convention: `prepare` returns a new value, so a
/// cancelled planning attempt cannot mutate the earlier adoption state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BlobMergeAdoption {
    pub merges: Vec<InventoryMerge>,
    pub output_hashes: HashMap<String, String>,
    pub guards: Vec<MergeInputFile>,
}

#[derive(Debug)]
pub enum BlobMergeAdoptionError {
    Inventory(String),
    MissingOwnedMerge(String),
    AmbiguousOwnedMerge(String),
    InvalidItemKey(String),
    Build(MergeBuildError),
}

impl fmt::Display for BlobMergeAdoptionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Inventory(message)
            | Self::MissingOwnedMerge(message)
            | Self::AmbiguousOwnedMerge(message)
            | Self::InvalidItemKey(message) => f.write_str(message),
            Self::Build(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for BlobMergeAdoptionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Build(error) => Some(error),
            _ => None,
        }
    }
}

impl From<MergeBuildError> for BlobMergeAdoptionError {
    fn from(value: MergeBuildError) -> Self {
        Self::Build(value)
    }
}

impl BlobMergeAdoption {
    /// Empty adoption state corresponding to C# `BlobMergeAdoption.None`.
    pub fn none() -> Self {
        Self::default()
    }

    /// Adopt previously recorded ordinary merges for loose files included in
    /// the current plan. An unregistered output is rejected because its
    /// original ownership and recovery data cannot be reconstructed safely.
    pub fn prepare(
        context: &BlobMergeAdoptionContext<'_>,
        plan: &MergePlan,
        earlier: &Self,
    ) -> Result<Self, BlobMergeAdoptionError> {
        let paths: Vec<&str> = plan
            .source_files
            .as_deref()
            .unwrap_or_default()
            .iter()
            .filter(|file| file.mod_name.eq_ignore_ascii_case(context.loose_mod_name))
            .map(|file| file.path.as_str())
            .collect();

        if paths.is_empty() {
            return Ok(earlier.clone());
        }

        let inventory = match context.inventory_path {
            Some(path) => MergeInventorySnapshot::read(path),
            None => MergeInventorySnapshot::default(),
        };
        if let Some(error) = inventory.load_error {
            return Err(BlobMergeAdoptionError::Inventory(format!(
                "The merge inventory could not be read safely: {error}"
            )));
        }

        let mut result = earlier.clone();
        for path in paths {
            if context
                .retained_adoptions
                .iter()
                .any(|merge| is_merge_of(merge, path))
                || result.merges.iter().any(|merge| is_merge_of(merge, path))
            {
                continue;
            }

            let matching: Vec<&InventoryMerge> = inventory
                .merges
                .iter()
                .filter(|merge| {
                    !merge.is_blob_merge()
                        && merge.kind() == InventoryMergeKind::Script
                        && merge
                            .merged_mod_name
                            .eq_ignore_ascii_case(context.loose_mod_name)
                        && is_merge_of(merge, path)
                })
                .collect();

            let entry = match matching.as_slice() {
                [] => {
                    return Err(BlobMergeAdoptionError::MissingOwnedMerge(format!(
                        "An existing merge already owns {path}. Remove that merge before rebuilding."
                    )));
                }
                [entry] => *entry,
                _ => {
                    return Err(BlobMergeAdoptionError::AmbiguousOwnedMerge(format!(
                        "More than one inventory record owns {path}; refusing ambiguous adoption."
                    )));
                }
            };

            let normalized_path = normalize_relative(path);
            // Validate the source-relative portion independently. Embedding an
            // absolute path after the managed prefix would otherwise hide its
            // root marker from the outer safe_path check on Unix.
            validate_relative_source_path(&normalized_path)?;
            let relative = format!(
                "{}/content/scripts/{}",
                context.loose_mod_name, normalized_path
            );
            let physical = safe_path(context.mods_directory, Path::new(&relative))?;
            let hash = hash_file(&physical)?;
            let physical_text = physical.to_string_lossy().into_owned();

            result.merges.push(entry.clone());
            insert_ignore_ascii_case(&mut result.output_hashes, relative, hash.clone());
            result.guards.push(MergeInputFile::new(physical_text, hash));
        }

        Ok(result)
    }

    /// Replace the temporary loose-output owner with the original contributing
    /// mods recorded by the adopted ordinary merges.
    pub fn output_plan(
        &self,
        context: &BlobMergeAdoptionContext<'_>,
        plan: &MergePlan,
    ) -> Result<MergePlan, BlobMergeAdoptionError> {
        let mut output = plan.clone();
        output
            .included_mods
            .retain(|name| !name.eq_ignore_ascii_case(context.loose_mod_name));

        for index in 0..output.files.len() {
            let file = output.files[index].clone();
            let mut owners = Vec::new();
            for owner in &file.owners {
                if owner.eq_ignore_ascii_case(context.loose_mod_name) {
                    for merge in self.for_file(context, &file)? {
                        for source in &merge.mods {
                            push_unique_ignore_ascii_case(&mut owners, source.name.clone());
                        }
                    }
                } else {
                    push_unique_ignore_ascii_case(&mut owners, owner.clone());
                }
            }
            output.files[index].owners = owners;
        }

        Ok(output)
    }

    /// Return adopted ordinary merges contributing to a planned file. A merge
    /// is associated by its path or by a declaration identity present in the
    /// loose module's source file, matching the C# implementation.
    pub fn for_file(
        &self,
        context: &BlobMergeAdoptionContext<'_>,
        file: &PlannedFile,
    ) -> Result<Vec<InventoryMerge>, BlobMergeAdoptionError> {
        let mut keys = HashSet::new();
        for item in &file.items {
            keys.insert(item_key(item).map_err(BlobMergeAdoptionError::InvalidItemKey)?);
        }

        let mut paths = Vec::new();
        for module in context
            .modules
            .iter()
            .filter(|module| module.name.eq_ignore_ascii_case(context.loose_mod_name))
        {
            for source in &module.files {
                let path_matches = path_eq(&source.path, &file.path);
                let mut item_matches = false;
                if !path_matches {
                    for item in &source.items {
                        let key = item_key(item).map_err(BlobMergeAdoptionError::InvalidItemKey)?;
                        if keys.contains(&key) {
                            item_matches = true;
                            break;
                        }
                    }
                }
                if path_matches || item_matches {
                    push_unique_ignore_ascii_case(&mut paths, normalize_relative(&source.path));
                }
            }
        }

        let mut result = Vec::new();
        for merge in self.merges.iter().chain(context.retained_adoptions.iter()) {
            if paths.iter().any(|path| path_eq(path, &merge.relative_path)) {
                result.push(merge.clone());
            }
        }
        Ok(result)
    }

    /// Expected output hashes include outputs from the previously applied blob
    /// merge and ordinary merges adopted during this run. The returned map
    /// preserves original path spelling while replacing keys case-insensitively.
    pub fn replaceable_outputs(
        &self,
        context: &BlobMergeAdoptionContext<'_>,
    ) -> HashMap<String, String> {
        let mut outputs = HashMap::new();
        for (path, hash) in context.previous_outputs {
            insert_ignore_ascii_case(&mut outputs, path.clone(), hash.clone());
        }
        for (path, hash) in &self.output_hashes {
            insert_ignore_ascii_case(&mut outputs, path.clone(), hash.clone());
        }
        outputs
    }
}

fn validate_relative_source_path(path: &str) -> Result<(), BlobMergeAdoptionError> {
    let candidate = Path::new(path);
    let text = candidate.as_os_str().to_string_lossy();
    if candidate.is_absolute()
        || text.starts_with('\\')
        || text.starts_with('\\')
        || text.as_bytes().get(1) == Some(&b':')
    {
        return Err(BlobMergeAdoptionError::Build(MergeBuildError::InvalidData(
            "Expected a relative script source path.".into(),
        )));
    }

    let mut has_normal_component = false;
    for component in candidate.components() {
        match component {
            Component::Normal(_) => has_normal_component = true,
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(BlobMergeAdoptionError::Build(MergeBuildError::InvalidData(
                    "Script source path escapes its managed root.".into(),
                )));
            }
        }
    }
    if !has_normal_component {
        return Err(BlobMergeAdoptionError::Build(MergeBuildError::InvalidData(
            "Expected a non-empty relative script source path.".into(),
        )));
    }
    Ok(())
}

fn is_merge_of(merge: &InventoryMerge, path: &str) -> bool {
    path_eq(&merge.relative_path, path)
}

fn path_eq(left: &str, right: &str) -> bool {
    normalize_relative(left).eq_ignore_ascii_case(&normalize_relative(right))
}

fn normalize_relative(value: &str) -> String {
    value.replace('\\', "/").trim_start_matches("./").to_owned()
}

fn insert_ignore_ascii_case(map: &mut HashMap<String, String>, key: String, value: String) {
    if let Some(existing) = map
        .keys()
        .find(|existing| existing.eq_ignore_ascii_case(&key))
        .cloned()
    {
        map.insert(existing, value);
    } else {
        map.insert(key, value);
    }
}

fn push_unique_ignore_ascii_case(values: &mut Vec<String>, value: String) {
    if !values
        .iter()
        .any(|existing| existing.eq_ignore_ascii_case(&value))
    {
        values.push(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge_inventory::InventoryFileHash;
    use crate::merge_plan::{MergePlan, MergeSourceFile};
    use std::fs;
    use std::path::PathBuf;
    use wscompiler_core::ast::{FunctionDecl, FunctionSpecifiers, Item, SourceFile};

    fn temp_dir(label: &str) -> PathBuf {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "smr-adoption-{label}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn function(name: &str) -> Item {
        Item::FunctionItem(FunctionDecl {
            name: name.into(),
            specifiers: FunctionSpecifiers::default(),
            params: Vec::new(),
            return_type: None,
            body: None,
            annotation: None,
            compiled_flags: None,
            line: 1,
            uses_wrapped_method: false,
        })
    }

    fn inventory_merge(path: &str, merged_mod: &str, sources: &[&str]) -> InventoryMerge {
        InventoryMerge {
            relative_path: path.into(),
            bundle_name: None,
            merged_mod_name: merged_mod.into(),
            blob_merge_id: None,
            mods: sources
                .iter()
                .map(|name| InventoryFileHash {
                    name: (*name).into(),
                    ..InventoryFileHash::default()
                })
                .collect(),
        }
    }

    fn write_inventory(path: &Path, entries: &[InventoryMerge]) {
        let mut xml = String::from("<MergeInventory>");
        for entry in entries {
            xml.push_str("<Merge><RelativePath>");
            xml.push_str(&entry.relative_path);
            xml.push_str("</RelativePath>");
            if let Some(bundle_name) = &entry.bundle_name {
                xml.push_str("<BundleName>");
                xml.push_str(bundle_name);
                xml.push_str("</BundleName>");
            }
            xml.push_str("<MergedModName>");
            xml.push_str(&entry.merged_mod_name);
            xml.push_str("</MergedModName>");
            for source in &entry.mods {
                xml.push_str("<IncludedMod>");
                xml.push_str(&source.name);
                xml.push_str("</IncludedMod>");
            }
            if let Some(blob_merge_id) = &entry.blob_merge_id {
                xml.push_str("<BlobMergeId>");
                xml.push_str(blob_merge_id);
                xml.push_str("</BlobMergeId>");
            }
            xml.push_str("</Merge>");
        }
        xml.push_str("</MergeInventory>");
        fs::write(path, xml).unwrap();
    }

    fn plan_for(loose: &str, path: &str) -> MergePlan {
        MergePlan {
            source_files: Some(vec![MergeSourceFile {
                mod_name: loose.into(),
                path: path.into(),
            }]),
            ..MergePlan::default()
        }
    }

    fn module(loose: &str, path: &str, items: Vec<Item>) -> Vec<MergeModule> {
        vec![MergeModule::new(loose, vec![SourceFile::new(path, items)])]
    }

    #[test]
    fn no_loose_source_files_preserves_earlier_adoption_without_reading_inventory() {
        let root = temp_dir("no-paths");
        let previous = HashMap::from([("old.ws".into(), "OLD".into())]);
        let missing_inventory = root.join("missing.xml");
        let context = BlobMergeAdoptionContext {
            loose_mod_name: "mod000Merged",
            mods_directory: &root,
            inventory_path: Some(&missing_inventory),
            modules: &[],
            retained_adoptions: &[],
            previous_outputs: &previous,
        };
        let earlier = BlobMergeAdoption {
            merges: vec![inventory_merge("old.ws", "mod000Merged", &["modA"])],
            output_hashes: previous.clone(),
            guards: Vec::new(),
        };
        let actual = BlobMergeAdoption::prepare(&context, &MergePlan::default(), &earlier).unwrap();
        assert_eq!(actual, earlier);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn adopts_recorded_ordinary_script_merge_and_hashes_guard() {
        let root = temp_dir("adopt");
        let loose = "mod000Merged";
        let physical = root.join(loose).join("content/scripts/a.ws");
        fs::create_dir_all(physical.parent().unwrap()).unwrap();
        fs::write(&physical, b"function A() {}").unwrap();
        let inventory_path = root.join("MergeInventory.xml");
        let entry = inventory_merge("a.ws", loose, &["modA", "modB"]);
        write_inventory(&inventory_path, std::slice::from_ref(&entry));
        let previous = HashMap::new();
        let modules = module(loose, "a.ws", vec![function("A")]);
        let context = BlobMergeAdoptionContext {
            loose_mod_name: loose,
            mods_directory: &root,
            inventory_path: Some(&inventory_path),
            modules: &modules,
            retained_adoptions: &[],
            previous_outputs: &previous,
        };
        let actual = BlobMergeAdoption::prepare(
            &context,
            &plan_for(loose, "a.ws"),
            &BlobMergeAdoption::none(),
        )
        .unwrap();
        assert_eq!(actual.merges, vec![entry]);
        assert_eq!(actual.guards.len(), 1);
        assert_eq!(actual.guards[0].sha256, hash_file(&physical).unwrap());
        assert!(actual
            .output_hashes
            .contains_key(&format!("{loose}/content/scripts/a.ws")));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn refuses_unregistered_existing_loose_output() {
        let root = temp_dir("unregistered");
        let loose = "mod000Merged";
        let physical = root.join(loose).join("content/scripts/a.ws");
        fs::create_dir_all(physical.parent().unwrap()).unwrap();
        fs::write(&physical, b"hand edited").unwrap();
        let inventory_path = root.join("MergeInventory.xml");
        write_inventory(&inventory_path, &[]);
        let previous = HashMap::new();
        let context = BlobMergeAdoptionContext {
            loose_mod_name: loose,
            mods_directory: &root,
            inventory_path: Some(&inventory_path),
            modules: &[],
            retained_adoptions: &[],
            previous_outputs: &previous,
        };
        let error = BlobMergeAdoption::prepare(
            &context,
            &plan_for(loose, "a.ws"),
            &BlobMergeAdoption::none(),
        )
        .unwrap_err();
        assert!(error.to_string().contains("already owns"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_duplicate_inventory_ownership_instead_of_picking_one() {
        let root = temp_dir("duplicate");
        let loose = "mod000Merged";
        let physical = root.join(loose).join("content/scripts/a.ws");
        fs::create_dir_all(physical.parent().unwrap()).unwrap();
        fs::write(&physical, b"function A() {}").unwrap();
        let inventory_path = root.join("MergeInventory.xml");
        write_inventory(
            &inventory_path,
            &[
                inventory_merge("a.ws", loose, &["modA"]),
                inventory_merge("A.WS", loose, &["modB"]),
            ],
        );
        let previous = HashMap::new();
        let context = BlobMergeAdoptionContext {
            loose_mod_name: loose,
            mods_directory: &root,
            inventory_path: Some(&inventory_path),
            modules: &[],
            retained_adoptions: &[],
            previous_outputs: &previous,
        };
        let error = BlobMergeAdoption::prepare(
            &context,
            &plan_for(loose, "a.ws"),
            &BlobMergeAdoption::none(),
        )
        .unwrap_err();
        assert!(matches!(
            error,
            BlobMergeAdoptionError::AmbiguousOwnedMerge(_)
        ));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn does_not_adopt_blob_merge_or_non_script_inventory_records() {
        let root = temp_dir("wrong-kind");
        let loose = "mod000Merged";
        let physical = root.join(loose).join("content/scripts/a.ws");
        fs::create_dir_all(physical.parent().unwrap()).unwrap();
        fs::write(&physical, b"function A() {}").unwrap();
        let inventory_path = root.join("MergeInventory.xml");
        write_inventory(
            &inventory_path,
            &[
                InventoryMerge {
                    blob_merge_id: Some("blob-id".into()),
                    ..inventory_merge("a.ws", loose, &["modA"])
                },
                inventory_merge("a.xml", loose, &["modB"]),
            ],
        );
        let previous = HashMap::new();
        let context = BlobMergeAdoptionContext {
            loose_mod_name: loose,
            mods_directory: &root,
            inventory_path: Some(&inventory_path),
            modules: &[],
            retained_adoptions: &[],
            previous_outputs: &previous,
        };
        let error = BlobMergeAdoption::prepare(
            &context,
            &plan_for(loose, "a.ws"),
            &BlobMergeAdoption::none(),
        )
        .unwrap_err();
        assert!(matches!(
            error,
            BlobMergeAdoptionError::MissingOwnedMerge(_)
        ));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn retained_adoption_prevents_duplicate_inventory_lookup() {
        let root = temp_dir("retained");
        let loose = "mod000Merged";
        let previous = HashMap::new();
        let retained = vec![inventory_merge("a.ws", loose, &["modA"])];
        let malformed_inventory = root.join("malformed.xml");
        let context = BlobMergeAdoptionContext {
            loose_mod_name: loose,
            mods_directory: &root,
            inventory_path: Some(&malformed_inventory),
            modules: &[],
            retained_adoptions: &retained,
            previous_outputs: &previous,
        };
        let actual = BlobMergeAdoption::prepare(
            &context,
            &plan_for(loose, "a.ws"),
            &BlobMergeAdoption::none(),
        )
        .unwrap();
        assert!(actual.merges.is_empty());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn output_plan_replaces_loose_owner_with_original_sources() {
        let root = temp_dir("owners");
        let loose = "mod000Merged";
        let previous = HashMap::new();
        let modules = module(loose, "a.ws", vec![function("A")]);
        let adopted = BlobMergeAdoption {
            merges: vec![inventory_merge("a.ws", loose, &["modA", "modB", "modA"])],
            ..BlobMergeAdoption::default()
        };
        let context = BlobMergeAdoptionContext {
            loose_mod_name: loose,
            mods_directory: &root,
            inventory_path: None,
            modules: &modules,
            retained_adoptions: &[],
            previous_outputs: &previous,
        };
        let mut plan = plan_for(loose, "a.ws");
        plan.included_mods = vec!["modA".into(), loose.into(), "modB".into()];
        plan.files.push(PlannedFile {
            path: "a.ws".into(),
            items: vec![function("A")],
            compile: false,
            owners: vec![loose.into(), "modC".into()],
        });
        let output = adopted.output_plan(&context, &plan).unwrap();
        assert_eq!(output.included_mods, vec!["modA", "modB"]);
        assert_eq!(output.files[0].owners, vec!["modA", "modB", "modC"]);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn file_adoption_matches_by_path_case_insensitively() {
        let root = temp_dir("file-path");
        let loose = "mod000Merged";
        let previous = HashMap::new();
        let modules = module(loose, "A.WS", vec![function("A")]);
        let adopted = BlobMergeAdoption {
            merges: vec![inventory_merge("a.ws", loose, &["modA"])],
            ..BlobMergeAdoption::default()
        };
        let context = BlobMergeAdoptionContext {
            loose_mod_name: loose,
            mods_directory: &root,
            inventory_path: None,
            modules: &modules,
            retained_adoptions: &[],
            previous_outputs: &previous,
        };
        let file = PlannedFile {
            path: "a.ws".into(),
            items: Vec::new(),
            compile: false,
            owners: vec![],
        };
        assert_eq!(adopted.for_file(&context, &file).unwrap().len(), 1);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn file_adoption_matches_by_declaration_identity_across_paths() {
        let root = temp_dir("file-key");
        let loose = "mod000Merged";
        let previous = HashMap::new();
        let modules = module(loose, "original.ws", vec![function("SharedFunction")]);
        let adopted = BlobMergeAdoption {
            merges: vec![inventory_merge("original.ws", loose, &["modA"])],
            ..BlobMergeAdoption::default()
        };
        let context = BlobMergeAdoptionContext {
            loose_mod_name: loose,
            mods_directory: &root,
            inventory_path: None,
            modules: &modules,
            retained_adoptions: &[],
            previous_outputs: &previous,
        };
        let file = PlannedFile {
            path: "planned.ws".into(),
            items: vec![function("SharedFunction")],
            compile: false,
            owners: vec![],
        };
        assert_eq!(
            adopted.for_file(&context, &file).unwrap()[0].relative_path,
            "original.ws"
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn replaceable_outputs_combines_previous_and_adopted_hashes_case_insensitively() {
        let root = temp_dir("replaceable");
        let previous = HashMap::from([
            ("MOD000MERGED/content/scripts/a.ws".into(), "OLD".into()),
            ("other/file.ws".into(), "OTHER".into()),
        ]);
        let adopted = BlobMergeAdoption {
            output_hashes: HashMap::from([
                ("mod000merged/content/scripts/A.WS".into(), "NEW".into()),
                ("mod000Merged/content/scripts/b.ws".into(), "B".into()),
            ]),
            ..BlobMergeAdoption::default()
        };
        let context = BlobMergeAdoptionContext {
            loose_mod_name: "mod000Merged",
            mods_directory: &root,
            inventory_path: None,
            modules: &[],
            retained_adoptions: &[],
            previous_outputs: &previous,
        };
        let outputs = adopted.replaceable_outputs(&context);
        assert_eq!(outputs.len(), 3);
        assert!(outputs.iter().any(|(path, hash)| path
            .eq_ignore_ascii_case("mod000merged/content/scripts/a.ws")
            && hash == "NEW"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_absolute_and_parent_escaping_source_paths() {
        let root = temp_dir("unsafe-path");
        let loose = "mod000Merged";
        let inventory_path = root.join("MergeInventory.xml");
        let unsafe_paths = ["../outside.ws", "/tmp/outside.ws", "C:\\\\outside.ws"];
        write_inventory(
            &inventory_path,
            &unsafe_paths
                .iter()
                .map(|path| inventory_merge(path, loose, &["modA"]))
                .collect::<Vec<_>>(),
        );
        let previous = HashMap::new();
        let context = BlobMergeAdoptionContext {
            loose_mod_name: loose,
            mods_directory: &root,
            inventory_path: Some(&inventory_path),
            modules: &[],
            retained_adoptions: &[],
            previous_outputs: &previous,
        };
        for path in unsafe_paths {
            let error = BlobMergeAdoption::prepare(
                &context,
                &plan_for(loose, path),
                &BlobMergeAdoption::none(),
            )
            .unwrap_err();
            assert!(
                matches!(error, BlobMergeAdoptionError::Build(_)),
                "{path}: {error}"
            );
        }
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn malformed_inventory_fails_closed_when_adoption_is_required() {
        let root = temp_dir("malformed");
        let loose = "mod000Merged";
        let physical = root.join(loose).join("content/scripts/a.ws");
        fs::create_dir_all(physical.parent().unwrap()).unwrap();
        fs::write(&physical, b"function A() {}").unwrap();
        let inventory_path = root.join("MergeInventory.xml");
        fs::write(&inventory_path, b"<MergeInventory><Merge>").unwrap();
        let previous = HashMap::new();
        let context = BlobMergeAdoptionContext {
            loose_mod_name: loose,
            mods_directory: &root,
            inventory_path: Some(&inventory_path),
            modules: &[],
            retained_adoptions: &[],
            previous_outputs: &previous,
        };
        let error = BlobMergeAdoption::prepare(
            &context,
            &plan_for(loose, "a.ws"),
            &BlobMergeAdoption::none(),
        )
        .unwrap_err();
        assert!(matches!(error, BlobMergeAdoptionError::Inventory(_)));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn output_hashes_preserve_original_key_spelling_when_replaced() {
        let mut map = HashMap::from([("Original/Path.ws".into(), "OLD".into())]);
        insert_ignore_ascii_case(&mut map, "original/path.WS".into(), "NEW".into());
        assert_eq!(map.len(), 1);
        assert_eq!(map.get("Original/Path.ws").map(String::as_str), Some("NEW"));
    }
}
