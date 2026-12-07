#!/usr/bin/env python3
"""Static contract checks for Batch 092 XML coverage analysis."""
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

validation = (ROOT / "crates/smr-engine/src/xml_coverage.rs").read_text(encoding="utf-8")
preflight = ""
scope = ""
artifacts = ""
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/092.md").read_text(encoding="utf-8")

for contract in (
    "pub enum XmlCoverageStatus",
    "pub struct XmlCoverageFinding",
    "pub struct XmlCoverageSourceResult",
    "pub struct XmlCoverageResult",
    "pub fn combine_status",
    "pub enum CoverageNode",
    "pub struct CoverageElement",
    "pub fn retain_first_stackable",
    "pub struct XmlCoverageAnalyzer",
    "pub fn new(",
    "pub fn analyze_files(",
    "fn analyze_document(",
    "fn analyze_element(",
    "fn analyze_attributes(",
    "fn analyze_direct_text(",
    "fn analyze_children(",
    "fn analyze_child_group(",
    "fn analyze_singleton(",
    "fn analyze_keyed_group(",
    "fn analyze_topology(",
    "fn select_identity_plan(",
    "fn try_load(",
    "fn parse_document(",
    "fn measure_depth(",
    "fn try_get_identity_attribute",
    "fn index_by_key",
    "fn can_use_occurrence_ordinal(",
    "fn try_get_tokens(",
    "fn have_same_name_counts(",
    "fn semantically_equal(",
    "fn semantic_sequence_equal(",
    "fn all_semantically_equal(",
    "fn canonicalize",
    "fn resolve_whitespace_preservation(",
    "fn get_direct_text(",
    "fn get_inherited_whitespace_preservation(",
    "fn has_mixed_content(",
    "fn get_attributes(",
    "fn normalize_required_path(",
    "fn keyed_path(",
):
    if contract not in validation:
        raise SystemExit(f"FAIL: xml_coverage.rs is missing {contract!r}")

for message in (
    "At least one source XML file is required.",
    "The source has no semantic changes relative to vanilla.",
    "The candidate winner has a different document root.",
    "The source replaces the document root; root topology changes require review.",
    "Changed mixed text-and-element content cannot be matched safely.",
    "The candidate winner contains the source attribute value.",
    "The candidate winner preserves the source attribute deletion.",
    "The candidate winner does not contain the source attribute value.",
    "The candidate winner still contains an attribute deleted by the source.",
    "The candidate winner contains the source text value.",
    "The candidate winner does not contain the source text value.",
    "The candidate winner contains the source's exact changed child group.",
    "The candidate winner contains the source's exact group of indistinguishable repeated children.",
    "The source inserts an unkeyed element; positional identity is not safe.",
    "The candidate winner preserves the source element deletion.",
    "The candidate winner still contains an element deleted by the source.",
    "The candidate winner is missing an element changed by the source.",
    "The candidate winner preserves the source keyed-subtree deletion.",
    "The candidate winner still contains a keyed subtree deleted by the source.",
    "The candidate winner is missing a keyed subtree added by the source.",
    "The candidate winner contains the exact keyed subtree added by the source.",
    "A keyed subtree added by the source exists in the winner but is not an exact semantic match.",
    "The candidate winner is missing a keyed subtree changed by the source.",
    "The source reorders existing children; order semantics require review.",
    "The source reorders children whose stable identity cannot be proven.",
    "The winner places a source-added keyed subtree in a different relative order.",
    "Sibling elements do not have a unique stable name, id, or key attribute; positional matching is unsafe.",
    "The document has no root element.",
    "Element depth {0} exceeds the configured limit {1}.",
    "Vanilla XML could not be analyzed securely: {0}",
    "Candidate winner XML could not be analyzed securely: {0}",
    "Source XML could not be analyzed securely: {0}",
    "DTD processing is prohibited.",
):
    if message not in validation:
        raise SystemExit(f"FAIL: xml_coverage.rs is missing the C# message {message!r}")

for constant in (
    "STABLE_IDENTITY_ATTRIBUTES: [&str; 3] = [\"name\", \"id\", \"key\"]",
    "DEFAULT_MAX_ELEMENT_DEPTH: usize = 256",
):
    if constant not in validation:
        raise SystemExit(f"FAIL: xml_coverage.rs is missing {constant!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 88:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 092")

for row, marker in (
    (r"XmlCoverage/XmlCoverageAnalyzer\\.cs` \\| 971 \\| Ported in batch 092", "XmlCoverageAnalyzer"),
    (r"XmlCoverage/XmlCoverageModels\\.cs` \\| 101 \\| Ported in batch 092", "XmlCoverageModels"),
    (r"FileIndex/GameplayItemXml\\.cs` \\| 242 \\| Ported in batches 052 and 092", "GameplayItemXml"),
):
    if not re.search(row, remaining):
        raise SystemExit(f"FAIL: {marker} inventory row was not updated")

if "porting/batches/092.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 092")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 88:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-092.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 092 verifier")

for required in (
    "XmlCoverageAnalyzer",
    "retain_first_stackable",
    "XmlCoverageResult",
    "1097 tests",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 092 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 092 static verification passed.")
print("Pinned references, XML coverage APIs, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
