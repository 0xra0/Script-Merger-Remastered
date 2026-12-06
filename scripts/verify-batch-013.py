from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def require(path: str, *needles: str) -> None:
    text = (ROOT / path).read_text(encoding="utf-8")
    missing = [needle for needle in needles if needle not in text]
    if missing:
        raise SystemExit(f"{path}: missing {missing}")


require(
    "crates/wscompiler-core/src/recovery/enum_resolver.rs",
    "pub struct EnumResolver",
    "pub fn read_enums_from_sources",
    "pub fn read_enums(",
    "pub fn is_extension",
    "pub fn has_automatic_members",
    "pub fn decode_constant",
    "with_automatic_bindings_required",
    "original automatic enum numbering context is unavailable",
    "extends_vanilla_enum_using_first_free_number",
    "signed_compact_enum_is_decoded_only_for_signed_domain",
)
require(
    "crates/wscompiler-core/src/recovery/blob_comparison.rs",
    "pub fn function_identity",
    "pub fn function_contract",
    "pub fn instructions(",
    "instruction.rt_end + value",
    "instruction.float.to_bits()",
    "strips_line_markers_and_preserves_float_bits",
)
require(
    "crates/wscompiler-core/src/recovery/source_writer.rs",
    "pub fn write_source",
    "pub fn write_expression",
    "pub fn format_type",
    "pub fn format_float",
    "fn class(",
    "fn field(",
    "fn function(",
    "fn statement(",
    "four spaces per indentation level",
    "formats_exponents_without_changing_float_value",
)
require(
    "crates/wscompiler-core/src/recovery/default_source.rs",
    "pub struct DefaultSource",
    "pub fn new(",
    "pub fn try_write(",
    "DefaultValues::to_node",
    "node.children != value.children",
    "field_type",
    "writes_string_default_only_when_node_round_trips",
)
require(
    "crates/wscompiler-core/src/recovery/game_scripts.rs",
    "pub fn find_game_scripts_folder",
    "pub fn load_vanilla_enums",
    "for _ in 0..6",
    "OnceLock<Mutex",
)
require(
    "crates/wscompiler-core/src/recovery/model.rs",
    "pub enum RecoveryRequirement",
    "pub struct RecoveryIssue",
    "pub struct RecoveredFile",
    "pub struct RecoveredModule",
    "pub fn can_merge",
    "pub fn requires_compilation",
    "pub fn sources",
)
require(
    "crates/wscompiler-core/src/recovery/mod.rs",
    "pub use blob_comparison",
    "pub use enum_resolver",
    "pub use game_scripts",
    "pub use model",
    "pub use source_writer",
)
require("crates/wscompiler-core/src/lib.rs", "pub mod recovery;", "pub use recovery::{EnumMap")
require(
    "PORT_STATUS.md",
    "Batch 013 details",
)
require(
    "REMAINING-port.md",
)

print("Batch 013 static verification passed: enum resolution, game-script lookup, normalized blob contracts/instructions, inheritance-aware default source recovery, recovered-module records and canonical AST source writing.")
