//! Resolve the declared type of scoped field defaults using local, agreed and
//! inherited field metadata.
//!
//! This is the UI-independent counterpart of
//! `ModFileIndex.ScopedMembers.ResolveScopedMemberTypes`. The caller supplies
//! the file-index projections; this module does not inspect the filesystem.

use crate::blob_dependency_analysis::BlobDependencySource;
use crate::scoped_script_member::{ScopedScriptMember, ScopedScriptMemberError};
use crate::script_symbols::script_symbol_key;
use std::collections::{HashMap, HashSet};

/// One indexed source/member pair whose default type may need resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopedMemberTypeSource {
    pub source_name: String,
    pub member: ScopedScriptMember,
    /// Previously resolved type, preserved when this pass finds no better fact.
    pub resolved_type: Option<String>,
}

impl ScopedMemberTypeSource {
    pub fn new(source_name: impl Into<String>, member: ScopedScriptMember) -> Self {
        Self {
            source_name: source_name.into(),
            member,
            resolved_type: None,
        }
    }
}

/// Resolve types for default members in-place.
///
/// Precedence matches the C# index: a field in the same mod, the accumulated
/// scoped-field map, a type agreed by all indexed definitions, then the first
/// unambiguous inherited field found while walking the agreed parent chain.
/// Ambiguous field types and parent relationships are deliberately ignored.
pub fn resolve_scoped_member_types(
    sources: &mut [ScopedMemberTypeSource],
    scoped_field_types: &HashMap<String, String>,
    scoped_type_parents: &[(String, String)],
    dependency_sources: &[BlobDependencySource],
    loose_dependency_sources: &[BlobDependencySource],
) -> Result<(), ScopedScriptMemberError> {
    let mut own_types = HashMap::<(String, String), String>::new();
    let mut unique_types = HashMap::<String, Option<String>>::new();

    for source in sources.iter().filter(|source| !source.member.is_default) {
        let key = source.member.key()?.to_uppercase();
        own_types
            .entry((source.source_name.to_uppercase(), key.clone()))
            .or_insert_with(|| source.member.type_name.clone());

        let entry = unique_types
            .entry(key)
            .or_insert_with(|| Some(source.member.type_name.clone()));
        let has_conflicting_type = entry.as_ref().is_some_and(|existing| {
            existing.to_uppercase() != source.member.type_name.to_uppercase()
        });
        if has_conflicting_type {
            *entry = None;
        }
    }

    let mut field_types = HashMap::<String, String>::new();
    for (key, value) in scoped_field_types {
        field_types
            .entry(key.to_uppercase())
            .or_insert_with(|| value.clone());
    }

    let mut parent_candidates = HashMap::<String, (String, bool)>::new();
    for source in dependency_sources.iter().chain(loose_dependency_sources.iter()) {
        for parent in &source.metadata.type_parents {
            add_parent(&mut parent_candidates, &parent.name, &parent.parent);
        }
    }

    // Scoped type-parent facts follow compiled and loose dependency facts, as
    // in dependencySources.Concat(looseDependencySources).Concat(scopedParents).
    for (name, parent) in scoped_type_parents {
        add_parent(&mut parent_candidates, name, parent);
    }

    let parents: HashMap<String, String> = parent_candidates
        .into_iter()
        .filter_map(|(name, (parent, ambiguous))| {
            (!ambiguous).then_some((name, parent))
        })
        .collect();

    for source in sources.iter_mut().filter(|source| source.member.is_default) {
        let member = &source.member;
        let field_key = script_symbol_key(&["Fields", &member.owner, &member.name])?;
        let normalized_key = field_key.to_uppercase();
        let own_key = (source.source_name.to_uppercase(), normalized_key.clone());

        if let Some(own_type) = own_types.get(&own_key) {
            source.resolved_type = Some(own_type.clone());
        } else if let Some(scoped_type) = field_types.get(&normalized_key) {
            source.resolved_type = Some(scoped_type.clone());
        } else if let Some(Some(unique_type)) = unique_types.get(&normalized_key) {
            source.resolved_type = Some(unique_type.clone());
        }

        if source
            .resolved_type
            .as_deref()
            .is_none_or(str::is_empty)
        {
            let mut owner = member.owner.as_str();
            let mut visited = HashSet::<String>::new();

            loop {
                let owner_key = owner.to_uppercase();
                if !visited.insert(owner_key.clone()) {
                    break;
                }
                let Some(parent) = parents.get(&owner_key) else {
                    break;
                };
                let inherited_key =
                    script_symbol_key(&["Fields", parent.as_str(), member.name.as_str()])?
                        .to_uppercase();

                if let Some(inherited_type) = field_types.get(&inherited_key) {
                    source.resolved_type = Some(inherited_type.clone());
                    break;
                }
                if let Some(Some(inherited_type)) = unique_types.get(&inherited_key) {
                    source.resolved_type = Some(inherited_type.clone());
                    break;
                }
                owner = parent.as_str();
            }
        }
    }

    Ok(())
}

fn add_parent(
    parents: &mut HashMap<String, (String, bool)>,
    name: &str,
    parent: &str,
) {
    let key = name.to_uppercase();
    let entry = parents
        .entry(key)
        .or_insert_with(|| (parent.to_owned(), false));
    if entry.0.to_uppercase() != parent.to_uppercase() {
        entry.1 = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blob_dependency_analysis::{
        BlobDependencyMetadata, BlobDependencyTypeParent,
    };

    fn member(owner: &str, name: &str, type_name: &str, is_default: bool) -> ScopedScriptMember {
        ScopedScriptMember {
            owner: owner.to_owned(),
            name: name.to_owned(),
            type_name: type_name.to_owned(),
            flags: 0,
            binding: String::new(),
            value: String::new(),
            is_default,
            is_annotation: false,
        }
    }

    fn source(name: &str, owner: &str, field: &str, type_name: &str) -> ScopedMemberTypeSource {
        ScopedMemberTypeSource::new(name, member(owner, field, type_name, false))
    }

    fn default_source(name: &str, owner: &str, field: &str) -> ScopedMemberTypeSource {
        ScopedMemberTypeSource::new(name, member(owner, field, "", true))
    }

    fn dependency_source(name: &str, parents: &[(&str, &str)]) -> BlobDependencySource {
        BlobDependencySource {
            name: name.to_owned(),
            is_external: false,
            metadata: BlobDependencyMetadata {
                type_parents: parents
                    .iter()
                    .map(|(name, parent)| BlobDependencyTypeParent {
                        name: (*name).to_owned(),
                        parent: (*parent).to_owned(),
                    })
                    .collect(),
                ..BlobDependencyMetadata::default()
            },
            symbols: Vec::new(),
        }
    }

    fn resolve(
        sources: &mut [ScopedMemberTypeSource],
        field_types: &[(&str, &str)],
        parents: &[(&str, &str)],
        dependencies: &[BlobDependencySource],
        loose: &[BlobDependencySource],
    ) {
        let field_types = field_types
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect::<HashMap<_, _>>();
        let parents = parents
            .iter()
            .map(|(name, parent)| ((*name).to_owned(), (*parent).to_owned()))
            .collect::<Vec<_>>();
        resolve_scoped_member_types(sources, &field_types, &parents, dependencies, loose).unwrap();
    }

    #[test]
    fn same_mod_field_type_has_highest_precedence() {
        let mut sources = vec![
            source("modA", "Actor", "Health", "int"),
            source("modB", "Actor", "Health", "float"),
            default_source("modA", "Actor", "Health"),
        ];
        resolve(&mut sources, &[("Fields\\Actor\\Health", "byte")], &[], &[], &[]);
        assert_eq!(sources[2].resolved_type.as_deref(), Some("int"));
    }

    #[test]
    fn scoped_field_map_precedes_unique_cross_mod_type() {
        let mut sources = vec![
            source("modA", "Actor", "Health", "int"),
            default_source("modB", "Actor", "Health"),
        ];
        resolve(&mut sources, &[("fields\\actor\\health", "byte")], &[], &[], &[]);
        assert_eq!(sources[1].resolved_type.as_deref(), Some("byte"));
    }

    #[test]
    fn unique_agreed_type_is_used_when_no_higher_priority_fact_exists() {
        let mut sources = vec![
            source("modA", "Actor", "Health", "int"),
            source("modB", "Actor", "Health", "INT"),
            default_source("modC", "Actor", "Health"),
        ];
        resolve(&mut sources, &[], &[], &[], &[]);
        assert_eq!(sources[2].resolved_type.as_deref(), Some("int"));
    }

    #[test]
    fn conflicting_field_types_remain_unresolved() {
        let mut sources = vec![
            source("modA", "Actor", "Health", "int"),
            source("modB", "Actor", "Health", "float"),
            default_source("modC", "Actor", "Health"),
        ];
        resolve(&mut sources, &[], &[], &[], &[]);
        assert_eq!(sources[2].resolved_type, None);
    }

    #[test]
    fn inherited_type_is_found_through_agreed_parent_chain() {
        let mut sources = vec![default_source("modA", "Child", "Health")];
        resolve(
            &mut sources,
            &[("Fields\\Base\\Health", "int")],
            &[("Child", "Base")],
            &[],
            &[],
        );
        assert_eq!(sources[0].resolved_type.as_deref(), Some("int"));
    }

    #[test]
    fn inherited_type_can_come_from_unique_indexed_field_definitions() {
        let mut sources = vec![
            default_source("modA", "Child", "Health"),
            source("modB", "Base", "Health", "float"),
        ];
        resolve(&mut sources, &[], &[("Child", "Base")], &[], &[]);
        assert_eq!(sources[0].resolved_type.as_deref(), Some("float"));
    }

    #[test]
    fn ambiguous_parent_relationship_is_not_followed() {
        let mut sources = vec![default_source("modA", "Child", "Health")];
        resolve(
            &mut sources,
            &[("Fields\\BaseA\\Health", "int")],
            &[("Child", "BaseA"), ("child", "BaseB")],
            &[],
            &[],
        );
        assert_eq!(sources[0].resolved_type, None);
    }

    #[test]
    fn parent_facts_from_compiled_and_loose_dependencies_are_combined() {
        let mut sources = vec![default_source("modA", "Child", "Health")];
        let compiled = [dependency_source("compiled", &[("Child", "Base")])];
        let loose = [dependency_source("loose", &[("Base", "Root")])];
        resolve(
            &mut sources,
            &[("Fields\\Root\\Health", "int")],
            &[],
            &compiled,
            &loose,
        );
        assert_eq!(sources[0].resolved_type.as_deref(), Some("int"));
    }

    #[test]
    fn inheritance_cycles_terminate_without_inventing_a_type() {
        let mut sources = vec![default_source("modA", "A", "Health")];
        resolve(
            &mut sources,
            &[],
            &[("A", "B"), ("B", "A")],
            &[],
            &[],
        );
        assert_eq!(sources[0].resolved_type, None);
    }

    #[test]
    fn source_and_symbol_lookup_are_case_insensitive() {
        let mut sources = vec![
            source("MODA", "Actor", "Health", "int"),
            default_source("moda", "actor", "health"),
        ];
        resolve(&mut sources, &[], &[], &[], &[]);
        assert_eq!(sources[1].resolved_type.as_deref(), Some("int"));
    }

    #[test]
    fn existing_resolved_type_is_preserved_when_no_new_fact_is_available() {
        let mut default = default_source("modA", "Actor", "Health");
        default.resolved_type = Some("byte".to_owned());
        let mut sources = vec![default];
        resolve(&mut sources, &[], &[], &[], &[]);
        assert_eq!(sources[0].resolved_type.as_deref(), Some("byte"));
    }

    #[test]
    fn non_default_members_are_not_modified() {
        let mut sources = vec![source("modA", "Actor", "Health", "int")];
        resolve(&mut sources, &[], &[], &[], &[]);
        assert_eq!(sources[0].resolved_type, None);
    }

    #[test]
    fn unnamed_default_member_returns_the_shared_symbol_key_error() {
        let mut sources = vec![default_source("modA", "", "Health")];
        let field_types = HashMap::new();
        let error = resolve_scoped_member_types(&mut sources, &field_types, &[], &[], &[]);
        assert!(error.is_err());
    }
}
