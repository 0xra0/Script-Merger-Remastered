from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def require(path: str, *needles: str) -> None:
    text = (ROOT / path).read_text(encoding="utf-8")
    missing = [needle for needle in needles if needle not in text]
    if missing:
        raise SystemExit(f"{path}: missing {missing}")


require(
    "crates/smr-engine/src/blob_merging.rs",
    "pub struct BlobBodyComparisonRequest",
    "StringComparer.Ordinal",
    "pub struct MergeBodyComparison",
    "pub struct BlobPlanningCache",
    "pub fn prepare<F>(",
    'conflict.key.starts_with("type:")',
    'conflict.key.contains("/method:")',
    "conflict.original.is_some()",
    'std::iter::once("Vanilla")',
    "function.annotation.is_some()",
    "Compiler::prepare_references(",
    "Compiler::compile_sources(",
    "BlobDecompiler::recover_with_enums(",
    "recovered.can_merge()",
    "function_contract(&left, left_method)",
    "function_contract(&right, right_method)",
    "ControlFlowComparison::read_with_context(",
    "left_flow.graph != right_flow.graph",
    "if !conflict_succeeded",
    "cache.record_attempt(",
    "cache.artifacts.insert(",
    "pub fn prepare_without_progress(",
    "attempt_identity_keeps_repeated_inputs_but_sorts_by_mod",
    "ordinal_cmp",
    "ordinal_sort_matches_dotnet_utf16_code_unit_order",
    "function_identity_includes_compiled_flags_not_written_to_source",
)
require(
    "crates/smr-engine/src/lib.rs",
    "pub mod blob_merging;",
    "prepare_blob_body_comparisons",
    "BlobBodyComparisonRequest",
    "BlobPlanningCache",
)
require(
    "crates/smr-app/src/main.rs",
    'RichText::new("Batch 019")',
    "round-trip-verified method-body comparison service",
    "Blob inventory/preflight",
)
require(
    "PORT_STATUS.md",
    "Batch 018 details",
    "persistent compressed disk artifact cache",
)
require(
    "REMAINING-port.md",
    "BlobBodyComparisons.cs",
)

source = (ROOT / "crates/smr-engine/src/blob_merging.rs").read_text(encoding="utf-8")
if source.count("#[test]") < 6:
    raise SystemExit("expected at least six regression tests")

print("Batch 018 static verification passed: method-body eligibility, Vanilla-first round-trip compile/recovery, contract/control-flow checks, all-sides cache publication and engine exports are represented.")
