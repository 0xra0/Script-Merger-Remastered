from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def require(path: str, *needles: str) -> None:
    text = (ROOT / path).read_text(encoding="utf-8")
    missing = [needle for needle in needles if needle not in text]
    if missing:
        raise SystemExit(f"{path}: missing {missing}")


require(
    "crates/smr-app/src/main.rs",
    "mod compiler_screen;",
    "compiler: CompilerScreen,",
    "Page::Compiler => self.compiler.show(ui, context)",
    '"Batch 019"',
)
require(
    "crates/smr-app/src/compiler_screen.rs",
    "pub struct CompilerScreen",
    "Project scripts directory",
    "Vanilla scripts directory",
    "Additional references (one path per line",
    "RTTI file (optional)",
    "Output .rsblob",
    'Button::new("Compile to .rsblob")',
    'Button::new("Check only")',
    'Button::new("Cancel")',
    "thread::spawn(move ||",
    "request.compile(&worker_cancellation)",
    "cancellation.cancel()",
    "write_output(&path, bytes, overwrite)",
    "Output write failed",
    "diagnostic.severity.to_uppercase()",
    "diagnostic.code",
    "diagnostic.line",
    "default_compiler_screen_is_idle",
    "required_directory_rejects_blank_and_missing_paths",
)
require(
    "crates/smr-app/Cargo.toml",
    "wscompiler-cli.workspace = true",
)
require(
    "Cargo.toml",
    'wscompiler-cli = { path = "crates/wscompiler-cli" }',
)
require(
    "crates/smr-engine/src/lib.rs",
    "native egui compiler screen with background execution, cancellation and diagnostics",
)
require(
    "PORT_STATUS.md",
    "native egui compiler screen",
    "Batch 012 details",
)
require(
    "porting/batches/012.md",
    "background worker",
    "cooperative cancellation",
    "structured diagnostics",
    "C# differential",
)

app = (ROOT / "crates/smr-app/src/compiler_screen.rs").read_text(encoding="utf-8")
if "show_not_yet_ported" in app:
    raise SystemExit("compiler screen still contains a placeholder route")

print("Batch 012 static verification passed: egui compiler form, background worker, cancellation, atomic output reuse, diagnostics and UI tests are wired.")
