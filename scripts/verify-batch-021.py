#!/usr/bin/env python3
"""Static source-contract checks for Batch 021; not a Rust compiler substitute."""
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]
catalog = (ROOT / "crates/smr-engine/src/declaration_catalog.rs").read_text()
scope = (ROOT / "crates/smr-engine/src/merge_dependency_scope.rs").read_text()
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text()
cache = (ROOT / "crates/smr-engine/src/merge_plan_cache.rs").read_text()
csharp_catalog = (ROOT / "src/WitcherScriptMerger.Engine/Merging/DeclarationCatalog.cs").read_text()
csharp_scope = (ROOT / "src/WitcherScriptMerger.Engine/Merging/MergeDependencyScope.cs").read_text()

catalog_apis = [
    "pub fn new(", "pub fn providers(", "pub fn wraps_native(",
    "pub fn uses(", "pub fn phase_dependencies(", "pub fn signature_uses(",
    "pub fn resolve_method(", "fn type_of(", "fn read_expr(",
    "fn read_statement(", "fn find_owner(", "fn field_owner(",
]
for api in catalog_apis:
    assert api in catalog, f"missing declaration catalog API: {api}"

for variant in [
    "ExprKind::Ident", "ExprKind::ThisExpr", "ExprKind::ParentExpr",
    "ExprKind::SuperExpr", "ExprKind::Cast", "ExprKind::New",
    "ExprKind::Member", "ExprKind::Call", "ExprKind::Index",
    "ExprKind::Ternary", "ExprKind::DefaultArray", "ExprKind::DefaultStruct",
    "ExprKind::Sequence", "ExprKind::Postfix", "ExprKind::Binary",
    "ExprKind::Assign", "ExprKind::Unary",
]:
    assert variant in catalog, f"missing expression dependency case: {variant}"

for statement in [
    "StmtKind::VarStmt", "StmtKind::ExprStmt", "StmtKind::IfStmt",
    "StmtKind::WhileStmt", "StmtKind::DoWhileStmt", "StmtKind::ForStmt",
    "StmtKind::SwitchStmt", "StmtKind::ReturnStmt", "StmtKind::DeleteStmt",
    "StmtKind::BlockStmt",
]:
    assert statement in catalog, f"missing statement dependency case: {statement}"

scope_apis = [
    "pub fn create(", "module.is_blob || module.files.is_empty()",
    "plan.source_files", "plan.external_edges", "unparsed_files",
    "unparsed_identifiers", "catalog.phase_dependencies(item)",
    "catalog.resolve_method", "node.provides.iter().any",
    "defined_symbols: Some(defined_symbols)", "used_symbols: Some(used_symbols)",
]
for api in scope_apis:
    assert api in scope, f"missing dependency-scope behavior: {api}"

for symbol in ["theGame", "thePlayer", "theCamera", "theSound", "theDebug", "theTimer", "theInput", "theTelemetry", "theHud"]:
    assert f'("{symbol}"' in catalog, f"missing built-in global: {symbol}"

for method in ["Providers(", "Declares(", "Defines(", "WrapsNative(", "PhaseDependencies(", "SignatureUses(", "ResolveMethod(", "TypeOf(", "ReadExpr(", "ReadStatement(", "FindOwner(", "FieldOwner("]:
    assert method in csharp_catalog, f"C# reference method not accounted for: {method}"
assert "MergeDependencyScope Create(" in csharp_scope
assert "pub mod merge_dependency_scope;" in lib
assert "pub fn declared_names_from_symbols" in cache
assert "pub fn declared_names<'a>" in scope

for test_name in [
    "phase_dependencies_include_inherited_method_and_field_uses",
    "signature_uses_excludes_function_body_dependencies",
    "provider_prefers_loose_type_over_blob_copy",
]:
    assert test_name in catalog, f"missing catalog regression test: {test_name}"
for test_name in [
    "scope_includes_selected_loose_files_and_transitive_symbol_providers",
    "loose_modules_are_scoped_per_file_when_a_saved_plan_names_one_file",
    "compiled_blob_scope_is_indivisible_and_maps_changes_to_vanilla_paths",
    "external_edges_add_only_matching_blob_modules_to_scope",
    "unparsed_module_without_identifiers_is_conservatively_affected",
    "declared_names_strip_the_symbol_prefix_and_owner",
    "method_link_symbols_are_resolved_against_each_linked_owner",
]:
    assert test_name in scope, f"missing scope regression test: {test_name}"

status = (ROOT / "PORT_STATUS.md").read_text()
remaining = (ROOT / "REMAINING-port.md").read_text()
complete_status = re.search(r"Complete C# source counterparts:\*\* (\d+) of 252", status)
partial_status = re.search(r"Partial counterparts:\*\* (\d+)", status)
complete_inventory = re.search(r"Ported source files:\*\* (\d+)", remaining)
partial_inventory = re.search(r"Partial source files:\*\* (\d+)", remaining)
assert complete_status and int(complete_status.group(1)) >= 45
assert partial_status and int(partial_status.group(1)) >= 5
assert complete_inventory and int(complete_inventory.group(1)) >= 45
assert partial_inventory and int(partial_inventory.group(1)) >= 5

print("Batch 021 static verification passed: RTTI-backed declaration catalog, inherited type/member dependency analysis, signature/body traversal and MergeDependencyScope.Create graph closure are represented.")
