from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

def require(path: str, *needles: str) -> None:
    text = (ROOT / path).read_text(encoding="utf-8")
    missing = [needle for needle in needles if needle not in text]
    if missing:
        raise SystemExit(f"{path}: missing {missing}")

require(
    "crates/wscompiler-core/src/compiler.rs",
    "pub struct CompilationResult",
    "pub fn compile_directory_with_cancel",
    "Assembler::assemble_prepared(&prepared)",
    "NameCollisions::find(&assembled.bytes, &prepared.symbols)",
    'code: "C005"',
    'code: "W001"',
    'code: "CANCEL"',
    "pub fn cancel_process()",
)
require(
    "crates/wscompiler-cli/src/lib.rs",
    "pub fn run(args: &[String])",
    "pub fn run_with_context(",
    "pub fn write_output(",
    "commit_temporary_file",
    "Compiler::compile_directory_with_cancel",
    "pub fn to_json_line(&self)",
    "Cancelled; output was not replaced.",
)
require(
    "crates/wscompiler-cli/src/main.rs",
    "fn install_interrupt_handler()",
    "handle_interrupt",
    "SetConsoleCtrlHandler",
    "wscompiler_cli::run(&arguments)",
)
require(
    "crates/smr-engine/src/lib.rs",
    "pub struct CompilerRequest",
    "pub fn compile(&self, cancellation: &CancellationToken) -> CompilationResult",
    "Compiler::compile_directory_with_cancel",
)
require(
    "crates/wscompiler-core/src/compiler.rs",
    "compiles_a_small_enum_only_project_through_blob_assembly",
    "pre_cancelled_directory_compile_returns_cancel_diagnostic_without_blob",
)
require(
    "crates/wscompiler-cli/src/lib.rs",
    "runner_compiles_to_requested_output_and_emits_success_json",
    "runner_check_failure_does_not_create_output",
    "output_commit_preserves_existing_file_without_overwrite_and_replaces_with_overwrite",
    "runner_emits_single_json_diagnostic_for_cli_errors",
)
require("crates/wscompiler-cli/Cargo.toml", 'name = "wscompiler"', 'path = "src/main.rs"')
require("PORT_STATUS.md", "Batch 011 details", "No byte-for-byte parity claim")
require("porting/batches/011.md", "Compilation.cs", "Program.cs", "C# differential")

print("Batch 011 static verification passed: compiler-to-assembler orchestration, post-assembly diagnostics, cancellation, executable CLI, transactional output and engine service are present.")
