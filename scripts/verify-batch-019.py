from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def require(path: str, *needles: str) -> None:
    text = (ROOT / path).read_text(encoding="utf-8")
    missing = [needle for needle in needles if needle not in text]
    if missing:
        raise SystemExit(f"{path}: missing {missing}")


require(
    "crates/smr-engine/src/artifacts.rs",
    "pub struct BlobMergeArtifactCache",
    "MAXIMUM_ARTIFACT_BYTES",
    "MAXIMUM_DISK_FILES",
    "MAXIMUM_DISK_BYTES",
    "GzDecoder",
    "GzEncoder",
    "Sha256",
    "PAYLOAD_MAGIC",
    "pub fn read_body_comparison",
    "pub fn write_body_comparison",
    "pub fn prune",
    "corrupt_checksum_is_a_cache_miss_and_removes_the_entry",
    "pruning_removes_artifacts_from_other_engine_fingerprints",
    "sha256_hex_uses_the_standard_digest",
)
require(
    "crates/smr-engine/src/compiler_references.rs",
    "pub struct CompilerReferenceSource",
    "pub struct CompilerReferenceReadPath",
    "pub fn resolve_compiler_references",
    "blob_references::read_bytes",
    "Parser::parse_source(&text, true)",
    "existing_loose_merge",
    "has_disabled_files",
    "active_blob_sources_are_passed_as_reference_paths",
    "retained_loose_merge_is_reparsed_without_function_bodies",
    "disabled_source_read_inside_mod_uses_declaration_inputs",
    "ordinary_loose_source_uses_the_scripts_directory",
    "disabled_path_requires_a_directory_boundary",
    "ordinal_ignore_case_char_eq",
)
require(
    "crates/smr-engine/src/blob_comparison.rs",
    "pub struct BlobMergeComparisonContext",
    "pub struct BlobMergeComparisonFiles",
    "MAXIMUM_COMPARISON_PATH_LENGTH",
    "encode_utf16().count()",
    "pub fn describe",
    "pub fn label",
    "pub fn first",
    "pub fn second",
    "pub fn original",
    "pub fn output",
    "impl Drop for BlobMergeComparisonFiles",
    "comparison_files_fall_back_when_workspace_path_exceeds_utf16_limit",
)
require(
    "crates/smr-engine/src/blob_merging.rs",
    "pub fn prepare_with_artifact_cache",
    "read_body_comparison(\"body-comparison\"",
    "write_body_comparison(\"body-comparison\"",
    "persistent.record_build()",
    "if !conflict_succeeded",
    "set_compiler_references",
)
require(
    "crates/smr-engine/src/lib.rs",
    "pub mod artifacts;",
    "pub mod compiler_references;",
    "pub mod blob_comparison;",
    "BlobMergeArtifactCache",
    "resolve_compiler_references",
    "prepare_blob_body_comparisons_with_artifact_cache",
)
require("crates/smr-engine/Cargo.toml", "flate2.workspace = true", "sha2.workspace = true")
require("Cargo.toml", 'flate2 = "1"', 'sha2 = "0.10"')
require("PORT_STATUS.md", "Batch 019 details", "persistent compressed disk artifact cache")
require("REMAINING-port.md", "BlobBodyComparisons.cs", "BlobMergeArtifacts.cs", "BlobMergeBuilder.cs")

print("Batch 019 static verification passed: persistent SHA-256/GZip artifact cache, compiler-reference discovery, comparison labels/temp files and body-comparison cache integration are represented.")
