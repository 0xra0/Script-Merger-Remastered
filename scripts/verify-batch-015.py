#!/usr/bin/env python3
"""Static source/API checks for statement and control-flow decompilation."""
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[1]
RUST_PATH = ROOT / "crates/wscompiler-core/src/recovery/decompiler.rs"
RUST = RUST_PATH.read_text(encoding="utf-8")
CSHARP = (ROOT / "src/WSCompiler.Core/Recovery/Decompiler.cs").read_text(encoding="utf-8")
MODULE = (ROOT / "crates/wscompiler-core/src/recovery/mod.rs").read_text(encoding="utf-8")

required = [
    "enum StatementKind", "struct Statement", "struct EmitContext",
    "pub fn decompile_body(", "pub fn is_body_complete(",
    "fn build_statements(", "fn resolve_switch_target(",
    "fn meaningful(", "fn prev(", "fn next(", "fn index_at(",
    "fn group_start(", "fn is_loop(", "fn is_do_while(", "fn emit(",
    "Op::SavePoint", "Op::JumpIfFalse", "Op::SwitchLabel", "Op::SwitchDefault",
    "StatementKind::Return", "StatementKind::Switch", "continue;",
    "jump to offset", "cases could not be read",
    "Bytecode nesting exceeds the recovery limit.",
]
missing = [marker for marker in required if marker not in RUST]
if missing:
    raise SystemExit(f"Batch 015 Rust implementation is missing: {missing}")

for marker in (
    "public List<string> DecompileBody(", "private List<Stmt> BuildStatements()",
    "private bool IsLoop(", "private bool IsDoWhile(", "private int Emit(",
    "case Op.SavePoint:", "case Op.JumpIfFalse:", "case Op.SwitchLabel:",
    "case Op.SwitchDefault:",
):
    if marker not in CSHARP:
        raise SystemExit(f"C# reference marker missing: {marker}")

if "pub use decompiler::{decompile_expression, Decompiler, DecompilerError, RecoveredExpression};" not in MODULE:
    raise SystemExit("Decompiler public type export disappeared")

for test in (
    "reconstructs_linear_statements_and_return_values",
    "skips_latent_save_point_values_without_emitting_source_statements",
    "reconstructs_if_branch_from_jump_target",
    "reconstructs_if_else_branches",
    "reconstructs_while_and_do_while_loops",
    "reconstructs_for_loop_from_same_line_init_condition_and_step",
    "reconstructs_switch_case_chain_and_default",
    "marks_unstructured_jumps_as_incomplete_instead_of_claiming_recovery",
):
    if f"fn {test}()" not in RUST:
        raise SystemExit(f"Missing control-flow regression test: {test}")

# Verify all statement kinds in the C# implementation have a Rust representation.
for kind in ("Line", "Nop", "Expr", "Return", "If", "Jump", "Switch", "Case", "Default"):
    if f"{kind}" not in RUST[RUST.index("enum StatementKind"):RUST.index("struct Statement")]:
        raise SystemExit(f"Missing Rust statement kind: {kind}")

if 'assert_eq!(contains.text, "items.Contains(\\\"k\\\")");' not in RUST:
    raise SystemExit("Existing expression regression fixture's nested string literal is malformed")
if "todo!()" in RUST or "unimplemented!()" in RUST:
    raise SystemExit("Unexpected decompiler placeholder found")

# Delimiter validation ignores comments, strings, character literals and lifetimes.
def check_delimiters(text: str) -> None:
    pairs = {"}": "{", ")": "(", "]": "["}
    stack = []
    i = 0
    while i < len(text):
        if text.startswith("//", i):
            end = text.find("\n", i + 2)
            i = len(text) if end < 0 else end + 1
            continue
        if text.startswith("/*", i):
            i += 2
            depth = 1
            while i < len(text) and depth:
                if text.startswith("/*", i):
                    depth += 1; i += 2
                elif text.startswith("*/", i):
                    depth -= 1; i += 2
                else:
                    i += 1
            continue
        if text[i] == '"':
            i += 1
            while i < len(text):
                if text[i] == "\\": i += 2
                elif text[i] == '"': i += 1; break
                else: i += 1
            continue
        if text[i] == "'":
            close = i + 2
            if i + 1 < len(text) and text[i + 1] == "\\": close = i + 3
            if close < len(text) and text[close] == "'":
                i = close + 1; continue
        char = text[i]
        if char in "{([": stack.append((char, i))
        elif char in "})]":
            if not stack or stack[-1][0] != pairs[char]:
                raise SystemExit(f"Unbalanced delimiter {char!r} at offset {i}")
            stack.pop()
        i += 1
    if stack:
        raise SystemExit(f"Unclosed delimiter {stack[-1][0]!r} at offset {stack[-1][1]}")

check_delimiters(RUST)
print("Batch 015 static verification passed: statement extraction, save points, jump indexing, if/else, loops, switch chains, body completeness and regression fixtures are represented.")
