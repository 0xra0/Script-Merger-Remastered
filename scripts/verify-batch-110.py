#!/usr/bin/env python3
"""Static contract checks for Batch 110 report localization."""
from __future__ import annotations

import hashlib
import json
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCE = "src/WitcherScriptMerger.Engine/FileIndex/PrecompiledConflictReport.cs"
manifest = (ROOT / "porting/csharp-reference.sha256").read_text(encoding="utf-8").splitlines()
expected = next((line.split()[0] for line in manifest if line.endswith("  " + REFERENCE)), None)
if expected is None:
    raise SystemExit(f"FAIL: C# reference is not pinned: {REFERENCE}")
actual = hashlib.sha256((ROOT / REFERENCE).read_bytes()).hexdigest()
if actual != expected:
    raise SystemExit(f"FAIL: pinned C# reference changed: {REFERENCE}")

report = (ROOT / "crates/smr-engine/src/precompiled_conflict_report.rs").read_text(encoding="utf-8")
catalog_document = json.loads((ROOT / "src/WitcherScriptMerger.Engine/Localization/ui_text_catalog.json").read_text(encoding="utf-8"))
catalog_english = {
    value.get("english", "")
    for value in catalog_document.values()
    if isinstance(value, dict)
}
declared = "\n".join(
    (ROOT / name).read_text(encoding="utf-8")
    for name in (
        "src/WitcherScriptMerger.Engine/Localization/UiText.BlobMerging.cs",
        "src/WitcherScriptMerger.Engine/Localization/UiText.Review.cs",
    )
)
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/110.md").read_text(encoding="utf-8")

MESSAGES = (
    ("PrecompiledConflicts", "Compiled script conflict — {0}"),
    ("PrecompiledConflicts", "{0} prevents the following mods' compiled additions from running:"),
    ("PrecompiledConflicts", "The mod.io implementation from {0} skips these conventional mods' compiled additions:"),
    ("PrecompiledConflicts", "Use a conventional installation of {0} to put these additions ahead of it."),
    ("PrecompiledConflicts", "This priority change does not restore loose-script changes."),
    ("PrecompiledConflicts", "Changing priority cannot restore these loose-script changes."),
    ("PrecompiledConflicts", "Use a compatible mod.io version, or switch to conventional copies before combining these changes."),
    ("PrecompiledConflicts", "{0}'s compiled version prevents these loose-script changes from running:"),
    ("PrecompiledConflicts", "Competing compiled versions — {0}"),
    ("PrecompiledConflicts", "These mods supply competing compiled definitions:"),
    ("ScopedMembers", "Competing script starting values — {0}"),
    ("ScopedMembers", "Competing script fields — {0}"),
    ("BlobMerge", "Merge unavailable—see the {0} enum conflict."),
)
for context, english in MESSAGES:
    if f'crate::ui_text::format_text(\n                "{context}",' not in report and f'crate::ui_text::t(\n            "{context}",' not in report and f'"{context}"' not in report:
        raise SystemExit(f"FAIL: the {context} catalog context is not used in the report")
    escaped = english.replace('"', '\\"')
    if escaped not in report:
        raise SystemExit(f"FAIL: report is missing the English message: {english[:60]!r}")
    if english not in catalog_english and english not in declared:
        raise SystemExit(f"FAIL: no C# catalog source declares the message: {english[:60]!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 110:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 110")

if not re.search(r"FileIndex/PrecompiledConflictReport\.cs` \| 288 \| .*(110|Completed)", remaining):
    raise SystemExit("FAIL: PrecompiledConflictReport inventory row was not updated")

if "porting/batches/110.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 110")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 110:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-110.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 110 verifier")

for required in (
    "UiText",
    "PrecompiledConflicts",
    "ScopedMembers",
    "1225",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 110 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 110 static verification passed.")
print("Pinned reference, catalog-driven messages, tests, docs and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
