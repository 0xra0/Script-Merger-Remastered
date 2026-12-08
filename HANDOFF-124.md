# Script Merger Remastered — Rust port handoff (through batch 129)

## State
- Repo: `/mnt/sata/projects/Script-Merger-Remastered-batch-022` (branch `master`),
  head `dfa5ac5` (batch 127), tree clean.
- 1,225 workspace tests / 0 failed.
- `cargo build --workspace` and `cargo clippy --workspace --all-targets`: zero warnings.
- Full sweep (`REDKIT_COMPILE_FULL_TREE=1 bash scripts/verify-diff-csharp.sh`): 84/84 PASS after the lint pass.
- GitHub: github.com/0xra0/Script-Merger-Remastered, default branch `main`, Rust-only index and history (C# reference, zips and patches untracked but kept on disk for validation).
- Differential suite: 84/84 PASS with the full-tree case
  (`REDKIT_COMPILE_FULL_TREE=1 bash scripts/verify-diff-csharp.sh`).
- Verifiers `scripts/verify-batch-040.py` … `124.py` all pass.
- Coverage: 155 complete C# counterparts / 17 partial / 80 not-yet
  (the not-yet set is WinForms UI only, intentionally replaced by egui).

## What the port covers
Engine (mod scan, load order, XML override pipeline, merge planning,
preflight, transactional blob merges, inventory, recovery, tools, updates,
localization, settings) and the witcherscript compiler + decompiler, all
with C# differential validation, including:
- full 1524-file REDkit vanilla tree compiling to a byte-identical
  `.rsblob` (6,360,176 bytes) with identical diagnostics **and ordering**;
- all 21 installed mod blobs decompiling byte-identically;
- three installed mods compiled against the real vanilla tree.

## egui shell (wired screens)
Overview, Mods + scan, Conflicts + search, Blob merges (readiness and
execution through KDiff3), Compiler, Tools (game launch, wcc_lite),
Settings (all portable keys, shortcuts editor, language switching).

## Known, documented limits
- WinForms UI files (`MainForm*`, `Controls/*`, `Theming/*`, `Program.cs`)
  have no Rust counterpart by design.
- `.NET` NFKC/legacy-encoding breadth in the XML subsystem.
- `CustomAccentColor` parsing and font/window-geometry application.
- The decompiler emits an empty argument for some recovered constructor
  calls — a defect the C# reference shares (verified byte-identical), so
  merges that hit it abort with C005 in both implementations.
- Global activation of keyboard shortcuts on shell actions.

## Useful commands
```
export PATH=/mnt/sata/system/rust/cargo/bin:$PATH
cargo test --workspace
bash scripts/verify-diff-csharp.sh                  # 82 checks (game corpus included)
REDKIT_COMPILE_FULL_TREE=1 bash scripts/verify-diff-csharp.sh   # 84 checks
python3 scripts/verify-batch-NNN.py                  # 040..124
cargo run -p wscompiler-cli -- compile --scripts <dir> --vanilla <dir> --out <dir> --json
cargo run -p smr-engine --example end_to_end_real -- <game-root> <redkit-scripts>
```
