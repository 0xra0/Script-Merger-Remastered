#!/usr/bin/env python3
"""Static contract checks for Batch 080 inventory merge outputs and conflict resolution."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/Conflicts/ConflictSearch.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/Conflicts/ConflictPreparation.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/FileIndex/ScanCaches.cs": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

validation = (ROOT / "crates/smr-engine/src/conflict_search.rs").read_text(encoding="utf-8")
preflight = ""
scope = ""
artifacts = ""
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/080.md").read_text(encoding="utf-8")

for contract in (
    "pub trait ConflictSearchItem",
    "pub fn find_mod_matches",
    "pub fn find_file_matches",
    "pub fn is_mod_name_match(",
    "pub fn is_file_match(",
    "pub fn matches_wildcard(",
    "pub struct ConflictPreparation",
    "pub fn prepare(",
    "pub fn clear_source_hashes(",
    "pub const SCAN_CACHE_FOLDER_NAMES",
    "pub fn clear_scan_caches(",
    "pub struct ScanCacheError",
    "fn is_link(",
):
    if contract not in validation:
        raise SystemExit(f"FAIL: conflict_search.rs is missing {contract!r}")

for message in (
    "A cache folder is a linked directory. No caches were removed.",
):
    if message not in validation:
        raise SystemExit(f"FAIL: conflict_search.rs is missing the C# message {message!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 76:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 080")

for row, marker in (
    (r"Conflicts/ConflictSearch\\.cs` \\| 104 \\| Ported in batch 080", "ConflictSearch"),
    (r"Conflicts/ConflictPreparation\\.cs` \\| 56 \\| Ported in batch 080", "ConflictPreparation"),
    (r"FileIndex/ScanCaches\\.cs` \\| 53 \\| Ported in batch 080", "ScanCaches"),
):
    if not re.search(row, remaining):
        raise SystemExit(f"FAIL: {marker} inventory row was not updated")

if "porting/batches/080.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 080")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 76:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-080.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 080 verifier")

for required in (
    "matches_wildcard",
    "ConflictPreparation",
    "SCAN_CACHE_FOLDER_NAMES",
    "Four tests",
    "1031 tests",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 080 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 080 static verification passed.")
print("Pinned references, search/preparation/cache APIs, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
