#!/usr/bin/env python3
"""Static contract checks for Batch 077 merge-output validation."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeCheckCache.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger.Engine/BlobMerging/BlobMergePlanCache.cs": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

validation = (ROOT / "crates/smr-engine/src/blob_merge_check_cache.rs").read_text(encoding="utf-8")
preflight = (ROOT / "crates/smr-engine/src/blob_merge_preflight.rs").read_text(encoding="utf-8")
scope = (ROOT / "crates/smr-engine/src/merge_dependency_scope.rs").read_text(encoding="utf-8")
artifacts = ""
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/077.md").read_text(encoding="utf-8")

for contract in (
    "pub fn source_identity(",
    "pub fn placement_fingerprint(",
    "pub fn active_paths(",
    "pub fn script_paths(",
    "pub fn matches_saved_source(",
    "pub fn read_inventory(",
    "pub fn managed_inventory_fingerprint(",
    "pub fn inventory_fingerprint(",
    "pub fn scope_sources(",
    "pub fn inspect_source(",
    "fn inventory_hash(",
    "fn identifier_words(",
):
    if contract not in validation:
        raise SystemExit(f"FAIL: blob_merge_check_cache.rs is missing {contract!r}")

for contract in ("pub fn settings_fingerprint(", "pub fn scope_fingerprint("):
    if contract not in preflight:
        raise SystemExit(f"FAIL: blob_merge_preflight.rs is missing {contract!r}")

if "pub fn plan_dependencies(" not in scope:
    raise SystemExit("FAIL: merge_dependency_scope.rs is missing plan_dependencies")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 76:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 077")

if not re.search(r"BlobMergeCheckCache\.cs` \| 426 \| Ported in batches 026 and 077", remaining):
    raise SystemExit("FAIL: BlobMergeCheckCache inventory row was not updated")

if "porting/batches/077.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 077")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 76:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-077.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 077 verifier")

for required in (
    "inventory_hash",
    "inspect_source",
    "plan_dependencies",
    "Seven tests",
    "1019 tests",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 077 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 077 static verification passed.")
print("Pinned references, check-cache helpers, plan dependencies, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
