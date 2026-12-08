# Script Merger Remastered — Rust

A native Rust reimplementation of [Script Merger Remastered](https://github.com/relapse12/Script-Merger-Remastered)
for The Witcher 3: Wild Hunt (Remastered / REDkit). It replaces the original
C#/WinForms application with a portable Rust workspace: the same WitcherScript
compiler and decompiler, the same mod-scanning and merge engine, and a native
egui desktop shell instead of WinForms.

![Script Merger Remastered (Rust) — the overview screen](assets/screenshot.png)

The port was developed batch by batch against the original C# sources and is
validated byte-for-byte against them:

- the full 1,524-file REDkit vanilla scripts tree compiles to a
  **byte-identical** `precompiled.rsblob` (6,360,176 bytes), with identical
  diagnostics in identical order;
- all 21 installed mod `.rsblob` archives in the reference installation
  **decompile byte-identically** to the C# reference output;
- three installed mods compile identically against the real vanilla tree, and
  the full scan → preflight → merge → compile pipeline was exercised end to
  end against a real game installation;
- 1,225 unit tests, and rustc + clippy at zero warnings.

## Workspace

| Crate | Contents |
| --- | --- |
| `crates/wscompiler-core` | WitcherScript lexer, parser, symbol binding, codegen, rsblob assembler, and the bytecode decompiler |
| `crates/wscompiler-cli` | The `WSCompiler` command-line tool (`compile`, `check`, `config`) |
| `crates/smr-engine` | Mod scanning, load order, XML override analysis, merge planning, preflight, transactional blob merges, inventory, recovery, tools, settings, localization |
| `crates/smr-app` | The egui desktop application (`script-merger-remastered`) |

## Building

Requires a Rust toolchain (edition 2021, tested with 1.98):

```sh
cargo build --release
cargo test --workspace
```

The GUI application is `target/release/script-merger-remastered`.

## Languages

The interface is translated through the same system as the original C#
application: language packs are JSON files in a `Languages/` folder next to
the executable, the `UiLanguage` setting selects the pack at startup, and
switching the language in *Settings* re-renders the whole UI live.

- **Export translation template…** writes a JSON (or CSV) template with every
  translatable string; blank translations fall back to English.
- **Import language pack…** validates and installs a completed JSON pack.
- **Import translated CSV…** installs a filled CSV template after asking for
  the language code and name.

A complete Polish pack ships with the sources in [`language-packs/pl.json`](language-packs/pl.json);
copy it into `Languages/` (next to the executable) and pick *Polski* in
Settings:

![The Polish interface](assets/screenshot-polish.png)

Packs are validated strictly, exactly like the C# reader: the file size,
format version, application id, language code, key hashes and the numbered
`{0}` placeholders of formatted strings are all checked, and a damaged pack
falls back to English instead of breaking the startup.

## Compiler CLI

```
WSCompiler compile --scripts <folder> [--vanilla <scripts-folder>]
    [--out <folder|file.rsblob>] [--overwrite] [--json]
    [--reference <scripts-folder|file.ws|file.rsblob>]...
    [--rtti <dump.xml|slim.txt|slim.txt.gz>]
WSCompiler check --scripts <folder> [--vanilla <scripts-folder>]
    [--reference <path>]... [--rtti <file>] [--json]
WSCompiler config --vanilla <scripts-folder>
```

- `compile` writes `precompiled.rsblob` (in the working directory by default);
  `--out` takes a folder or an explicit `.rsblob` filename, and an existing
  output is only replaced after a successful compilation.
- `check` runs the same checks without writing a blob.
- `--reference` adds declarations only; reference code is never included in
  the output. No installed mods are autodetected.
- `--rtti` overrides the embedded native declarations; vanilla scripts are
  still required.

## Engine examples

```sh
cargo run -p smr-engine --example scan_game_folder -- <game-or-mods-folder>
cargo run -p smr-engine --example end_to_end_real -- <game-root> <redkit-scripts>
```

`end_to_end_real` scans a real installation, builds a merge plan from the
detected conflicts, runs the transactional blob merge and compiles the result
with the bundled compiler.

## No downloads required

The text-merge engine is **built in**: `crates/smr-kdiff3` is a Rust port of the KDiff3 merge core (GNU diff + the diff3 alignment and auto-merge from [KDiff3](https://github.com/KDiff3/kdiff3), GPL-2.0 like the original, ported statement for statement from the 1.10.7 release line). With no KDiff3 configured, every automatic merge runs entirely in-process — nothing to download or install. Configure an external KDiff3 in Settings only if you want to resolve conflicts interactively in its merge editor; the built-in engine reports unsolved conflicts per merge instead.

The port is validated differentially against real KDiff3 1.10.7: on a 250-case randomized corpus (LF/CRLF/no-EOL inputs, empty files, duplicate and whitespace-only lines, conflicting and identical changes) every merge that real KDiff3 completes is reproduced **byte-for-byte**, and every case KDiff3 refuses (conflicts) is refused too.

## Platform notes

The GUI renders with OpenGL 2.0+ (glow) and falls back to wgpu (DirectX on Windows) when no OpenGL context is available. GPU-less virtual machines offer neither: putting Mesa for Windows' `x64/opengl32.dll` and companion DLLs next to the executable provides software rendering.

- Paths are handled with the platform separator throughout, so the same code
  runs on Linux and Windows.
- The desktop shell is egui; the original WinForms screens have no Rust
  counterpart by design. Keyboard shortcuts, language switching, themes and
  the settings editor follow the portable XML settings file of the original.
- The WitcherScript compiler is a faithful port, including its behaviour on
  inputs the C# reference rejects: a recovered mod blob that produces an
  invalid script aborts the merge with the same `C005` diagnostics the C#
  tool reports.

## Provenance

This is a reimplementation of the C# Script Merger Remastered. The original
project's licence and attribution apply to the design and behaviour ported
here; see the upstream repository for `COPYING.txt` and the licence notices
(`WSCompiler`, `W3Bundle`, `SM-Blob-Merging`, `Workbench`).
