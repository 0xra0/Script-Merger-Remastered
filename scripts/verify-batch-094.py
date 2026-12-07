#!/usr/bin/env python3
"""Static contract checks for Batch 094 bundled XML merge adoption."""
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

validation = (ROOT / "crates/smr-engine/src/bundled_xml_adoption.rs").read_text(encoding="utf-8")
preflight = ""
scope = ""
artifacts = ""
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/094.md").read_text(encoding="utf-8")

for contract in (
    "pub struct AdoptionResult",
    "pub enum SavedState",
    "pub fn read_saved_state(",
    "pub fn is_same_record(",
    "fn as_saved(",
    "pub fn verified_sources(",
    "pub fn adopt_verified_for_game(",
    "pub fn adopt_verified(",
    "fn require_adoptable_conflict(",
    "fn mod_groups(",
    "fn candidate_record(",
    "fn contributors(",
    "fn require_full_coverage(",
    "fn require_recorded_contributors(",
    "fn build_adopted_merge(",
    "fn replace_records(",
    "fn resolve_bundle_name(",
    "fn require_file(",
):
    if contract not in validation:
        raise SystemExit(f"FAIL: bundled_xml_adoption.rs is missing {contract!r}")

for message in (
    "Only bundled XML resources can be adopted as verified XML merges.",
    "An explicit candidate merged mod is required.",
    "contains missing or duplicate mod identities, so its source bundles are ambiguous",
    "Candidate merged mod '{0}' does not provide '{1}'.",
    "There are no lower-priority source mods to record for this conflict.",
    "The verified coverage set must contain every non-candidate source mod, and only those source mods.",
    "which this adoption would drop. Delete that merge, then adopt again.",
    "No source bundle was recorded for mod '{0}' and resource '{1}'.",
    "is not a file name.",
    "The {0} does not exist.",
):
    if message not in validation:
        raise SystemExit(f"FAIL: bundled_xml_adoption.rs is missing the C# message {message!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 88:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 094")

for row, marker in (
    (r"Inventory/BundledXmlMergeAdoptionService\\.cs` \\| 306 \\| Ported in batch 094", "BundledXmlMergeAdoptionService"),
):
    if not re.search(row, remaining):
        raise SystemExit(f"FAIL: {marker} inventory row was not updated")

if "porting/batches/094.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 094")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 88:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-094.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 094 verifier")

for required in (
    "BundledXmlMergeAdoptionService",
    "AdoptionResult",
    "read_saved_state",
    "1109 tests",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 094 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 094 static verification passed.")
print("Pinned references, adoption-service APIs, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
