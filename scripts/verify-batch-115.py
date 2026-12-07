#!/usr/bin/env python3
"""Static contract checks for Batch 115 app-shell wiring."""
from __future__ import annotations

import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
screen = (ROOT / "crates/smr-app/src/blob_merges_screen.rs").read_text(encoding="utf-8")
main = (ROOT / "crates/smr-app/src/main.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/115.md").read_text(encoding="utf-8")

for contract in (
    "preflight::inspect_file",
    "prepare_merge_checks",
    "plan_count()",
    "conflict_candidate_count()",
    "recovery_candidate_count()",
    "preparation_seconds()",
    "reused()",
    "blocking_enum",
    "merge_inputs",
    "blob_inputs",
):
    if contract not in screen:
        raise SystemExit(f"FAIL: blob_merges_screen.rs is missing {contract!r}")

if not re.search(r"Page::BlobMerges\s*=>\s*self\s*\n?\s*\.blob_merges\s*\n?\s*\.show\(ui", main):
    raise SystemExit("FAIL: main.rs does not route the BlobMerges page to the screen")
if 'Page::BlobMerges => self.show_not_yet_ported' in main:
    raise SystemExit("FAIL: the BlobMerges page still shows the placeholder")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 115:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 115")

if "porting/batches/115.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 115")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 115:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-115.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 115 verifier")

for required in (
    "inspect_file",
    "prepare_merge_checks",
    "1225",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 115 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 115 static verification passed.")
print("Readiness wiring, scan statistics, docs and installer hook are present.")
print("This does not replace cargo fmt/check/test or a manual UI run.")
