#!/usr/bin/env python3
"""Static contract checks for Batch 126 (warning-free build)."""
from __future__ import annotations

import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
engine = ROOT / "crates/smr-engine/src"
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/126.md").read_text(encoding="utf-8")

# No deprecated quick-xml attribute decoding may remain.
for path in engine.glob("*.rs"):
    if "decode_and_unescape_value" in path.read_text(encoding="utf-8"):
        raise SystemExit(f"FAIL: {path.name} still uses the deprecated decoder")
normalized = sum(
    path.read_text(encoding="utf-8").count("normalized_value(quick_xml::XmlVersion::Implicit1_0)")
    for path in engine.glob("*.rs")
)
if normalized < 7:
    raise SystemExit("FAIL: the normalized_value migration is incomplete")

ui = (engine / "ui_text.rs").read_text(encoding="utf-8")
if "#[allow(unused_assignments)]\npub fn read_csv" not in ui:
    raise SystemExit("FAIL: read_csv lost its documented allowance")
if "state = CsvState::Start;" not in ui:
    raise SystemExit("FAIL: the CSV state reset was removed again")

for gone, where in (
    ("fn map_remove", "blob_merge_preflight_scan.rs"),
    ("fn compact_applied", "blob_merge_transaction.rs"),
    ("fn has_directory_separator", "disabled_script_recovery_scan.rs"),
    ("fn attribute_by_local", "xml_coverage.rs"),
):
    if gone in (engine / where).read_text(encoding="utf-8"):
        raise SystemExit(f"FAIL: dead helper {gone} still exists in {where}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 126:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 126")

if "porting/batches/126.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 126")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 126:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-126.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 126 verifier")

for required in ("zero", "normalized_value", "1225", "82 PASS"):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 126 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 126 static verification passed.")
print("Deprecations migrated, dead code removed, CSV reset preserved, docs wired.")
