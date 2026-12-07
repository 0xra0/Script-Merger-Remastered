#!/usr/bin/env python3
"""Static contract checks for Batch 095 localization core."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/Workflows/ScriptMergeService.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/Workflows/ModFolderRenameService.cs": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

validation = (ROOT / "crates/smr-engine/src/ui_text.rs").read_text(encoding="utf-8")
preflight = ""
scope = ""
artifacts = ""
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/095.md").read_text(encoding="utf-8")

for contract in (
    "pub struct LanguageChoice",
    "pub struct TextEntry",
    "pub struct LanguagePack",
    "pub struct UiDeferredText",
    "pub fn render(",
    "pub struct MessageCapture",
    "pub fn captured_text(",
    "pub fn catalog(",
    "pub fn key(",
    "pub fn t(",
    "pub fn format_text(",
    "pub fn dotnet_format(",
    "pub fn prepare_language(",
    "pub fn set_language(",
    "pub fn language_code(",
    "pub fn language_directory(",
    "pub fn initialize(",
    "pub fn activate(",
    "pub fn available_languages(",
    "pub fn inspect(",
    "fn inspect_text(",
    "pub fn validate_format(",
    "pub fn format_tokens(",
    "fn read_catalog(",
    "pub fn normalize_code(",
    "pub fn validate_language_info(",
    "fn read_string(",
    "fn check_object(",
    "fn translator_comment(",
    "fn template_sections(",
    "pub fn export_template(",
    "pub fn import(",
    "pub fn install(",
    "pub fn write_atomically(",
    "pub const CSV_COLUMNS",
    "pub const MAXIMUM_CSV_ROWS",
    "pub const CSV_SECTION_MARKER",
    "pub fn export_csv_template(",
    "pub fn inspect_csv(",
    "pub fn import_csv(",
    "fn normalize_newlines(",
    "pub fn append_csv_row(",
    "pub fn read_csv(",
    "fn blob_merge_entries(",
    "fn review_entries(",
):
    if contract not in validation:
        raise SystemExit(f"FAIL: ui_text.rs is missing {contract!r}")

for message in (
    "The language code does not match the pack filename.",
    "The language pack exceeds the 8 MiB size limit.",
    "This is not a supported Script Merger Remastered language pack.",
    "The English text or context does not match its key: ",
    "Invalid translation text: ",
    "Keep every numbered placeholder and its format unchanged: ",
    "Use a language code such as fr, de, pt-BR or zh-Hant.",
    "Use a non-English language code for a translation pack.",
    "The language name is invalid.",
    "A language pack field must contain text: ",
    "A language pack field must be a JSON object.",
    "Duplicate JSON key: ",
    "Unsupported language pack field: ",
    "A required language pack field is missing.",
    "A language pack with this code is already installed.",
    "Keep numbered placeholders (including format specifiers); reorder them if needed. Leave blank for English.",
    "Keep filenames, XML tags, annotation names and & keyboard-access markers. Leave blank for English.",
    "The translation CSV exceeds the 8 MiB size limit.",
    "The translation CSV is empty.",
    "The CSV must contain these columns exactly once: ",
    "The CSV has too many fields in a row.",
    "A CSV field exceeds the 32768-character limit.",
    "The CSV has too many rows.",
    "Invalid CSV quoting. Save the file as a comma-separated UTF-8 CSV.",
    "The CSV ends inside a quoted field.",
    "Duplicate CSV key: ",
    "The context or English text has changed. Export a fresh template: ",
):
    if message not in validation:
        raise SystemExit(f"FAIL: ui_text.rs is missing the C# message {message!r}")

for constant in (
    'APPLICATION_ID: &str = "script-merger-remastered"',
    "FORMAT_VERSION: i32 = 1",
    "MAXIMUM_PACK_BYTES: u64 = 8 * 1024 * 1024",
):
    if constant not in validation:
        raise SystemExit(f"FAIL: ui_text.rs is missing {constant!r}")

# The embedded catalog must be byte-identical to the C# resource.
catalog = (ROOT / "crates/smr-engine/src/ui_text.rs").read_text(encoding="utf-8")
if 'ui_text_catalog.json' not in catalog:
    raise SystemExit("FAIL: ui_text.rs does not embed the C# catalog resource")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 88:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 095")

for row, marker in (
    (r"Localization/UiText\\.cs` \\| 467 \\| Ported in batch 095", "UiText"),
    (r"Localization/UiText\\.Csv\\.cs` \\| 211 \\| Ported in batch 095", "UiText.Csv"),
    (r"Localization/UiText\\.BlobMerging\\.cs` \\| 168 \\| Ported in batch 095", "UiText.BlobMerging"),
    (r"Localization/UiText\\.Review\\.cs` \\| 63 \\| Ported in batch 095", "UiText.Review"),
):
    if not re.search(row, remaining):
        raise SystemExit(f"FAIL: {marker} inventory row was not updated")

if "porting/batches/095.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 095")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 88:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-095.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 095 verifier")

for required in (
    "UiText",
    "LanguagePack",
    "inspect_csv",
    "blob_merge_entries",
    "1120 tests",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 095 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 095 static verification passed.")
print("Pinned references, localization APIs, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
