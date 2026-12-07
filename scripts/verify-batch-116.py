#!/usr/bin/env python3
"""Static contract checks for Batch 116 blob-merge execution wiring."""
from __future__ import annotations

import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
scan = (ROOT / "crates/smr-engine/src/blob_merge_preflight_scan.rs").read_text(encoding="utf-8")
settings = (ROOT / "crates/smr-engine/src/app_settings.rs").read_text(encoding="utf-8")
screen = (ROOT / "crates/smr-app/src/blob_merges_screen.rs").read_text(encoding="utf-8")
main = (ROOT / "crates/smr-app/src/main.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/116.md").read_text(encoding="utf-8")

for contract in (
    "pub fn sources(&self)",
    "pub fn current_settings(&self)",
    "pub fn inventory_path(&self)",
    "pub fn loose_mod_name(&self)",
):
    if contract not in scan:
        raise SystemExit(f"FAIL: the preflight scan is missing {contract!r}")

if "impl crate::workflow_contracts::EngineSettings for AppSettings" not in settings:
    raise SystemExit("FAIL: AppSettings does not implement EngineSettings")

for contract in (
    "preflight::prepare_execution",
    "smr_engine::blob_merge_workflow::run",
    "game_tools::run",
    "required_blob_sources",
    "new_merge_work_directory",
    "PersistentExecutionPlanCache::for_application_storage",
    "Create merge",
):
    if contract not in screen:
        raise SystemExit(f"FAIL: blob_merges_screen.rs is missing {contract!r}")

if not re.search(r"Page::BlobMerges\s*=>\s*self\s*\n?\s*\.blob_merges\s*\n?\s*\.show\(ui, &mut self\.scan, self\.settings\.as_ref\(\)\)", main):
    raise SystemExit("FAIL: main.rs does not pass the settings to the BlobMerges screen")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 116:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 116")

if "porting/batches/116.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 116")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 116:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-116.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 116 verifier")

for required in (
    "prepare_execution",
    "BlobMergeWorkflow",
    "KDiff3",
    "1225",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 116 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 116 static verification passed.")
print("Engine accessors, EngineSettings impl, execution flow, docs and installer hook are present.")
print("This does not replace cargo fmt/check/test or a manual merge run.")
