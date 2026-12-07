#!/usr/bin/env python3
"""Static contract checks for Batch 093 bundled XML merge verification."""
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

validation = (ROOT / "crates/smr-engine/src/bundled_xml_verification.rs").read_text(encoding="utf-8")
preflight = ""
scope = ""
artifacts = ""
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/093.md").read_text(encoding="utf-8")

for contract in (
    "pub struct BundledXmlVerificationSource",
    "pub struct BundledXmlVerificationRequest",
    "pub struct BundledXmlVerifiedSource",
    "pub struct BundledXmlInputSnapshot",
    "pub fn capture(",
    "pub struct BundledXmlInputLease",
    "pub fn acquire(",
    "pub struct BundledXmlMergeVerificationResult",
    "pub fn is_verified(",
    "pub fn ensure_inputs_unchanged(",
    "pub fn acquire_verified_input_lease(",
    "pub fn delete_successful_job(",
    "pub struct BundledXmlMergeVerificationService",
    "pub fn verify(",
    "fn verify_in_job(",
    "fn extract_resource(",
    "fn extract_sources(",
    "fn validate_request(",
    "fn require_staged_resource(",
    "fn verified_sources(",
    "fn capture_inputs(",
    "fn ensure_snapshots_match(",
    "fn write_report(",
    "fn try_write_failure_report(",
    "fn ensure_free_space(",
    "fn try_delete_directory(",
):
    if contract not in validation:
        raise SystemExit(f"FAIL: bundled_xml_verification.rs is missing {contract!r}")

for message in (
    "A bundled XML verification input is missing.",
    "changed after verification. Refresh conflicts and verify the existing merge again.",
    "The vanilla resource '{0}' could not be found. Semantic coverage cannot be proven without an ancestor.",
    "The XML extracted from the installed generated bundle is not byte-identical to Merged Bundle Content. Rebuild or refresh the generated bundle before adopting it.",
    "Only bundled XML resource paths can be verified.",
    "The bundled XML verification request is incomplete.",
    "At least one non-candidate source mod is required.",
    "Every source mod requires a name, bundle name, and bundle path.",
    "The source set contains the candidate or a duplicate mod identity.",
    "changed while it was being verified. Refresh conflicts and try again.",
    "Bundled XML Existing-Merge Verification",
    "No inventory record was added. Review the non-covered or ambiguous locations above.",
    "Diagnostic report:",
):
    if message not in validation:
        raise SystemExit(f"FAIL: bundled_xml_verification.rs is missing the C# message {message!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 88:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 093")

for row, marker in (
    (r"XmlCoverage/BundledXmlMergeVerificationModels\\.cs` \\| 265 \\| Ported in batch 093", "BundledXmlMergeVerificationModels"),
    (r"XmlCoverage/BundledXmlMergeVerificationService\\.cs` \\| 409 \\| Ported in batch 093", "BundledXmlMergeVerificationService"),
):
    if not re.search(row, remaining):
        raise SystemExit(f"FAIL: {marker} inventory row was not updated")

if "porting/batches/093.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 093")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 88:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-093.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 093 verifier")

for required in (
    "BundledXmlMergeVerificationService",
    "BundledXmlInputLease",
    "require_staged_resource",
    "1103 tests",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 093 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 093 static verification passed.")
print("Pinned references, bundled-verification APIs, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
