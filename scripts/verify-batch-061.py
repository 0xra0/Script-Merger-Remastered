#!/usr/bin/env python3
"""Static contract checks for Batch 061 ModFileIndex scan core."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCE = "src/WitcherScriptMerger.Engine/FileIndex/ModFileIndex.cs"
manifest = (ROOT / "porting/csharp-reference.sha256").read_text(encoding="utf-8").splitlines()
expected = next((line.split()[0] for line in manifest if line.endswith("  " + REFERENCE)), None)
if expected is None:
    raise SystemExit(f"FAIL: C# reference is not pinned: {REFERENCE}")
actual = hashlib.sha256((ROOT / REFERENCE).read_bytes()).hexdigest()
if actual != expected:
    raise SystemExit(f"FAIL: pinned C# reference changed: {REFERENCE}")

index = (ROOT / "crates/smr-engine/src/mod_file_index.rs").read_text(encoding="utf-8")
paths = (ROOT / "crates/smr-engine/src/game_paths.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/061.md").read_text(encoding="utf-8")

for contract in (
    "pub struct ModFileIndex",
    "pub struct ModSource",
    "pub struct ScanSettings",
    "pub struct ScanProgress",
    "pub fn build(",
    "pub fn discover_conventional_dlc_directories",
    "pub fn select_bundled_text_bundle_paths",
    "pub fn select_active_mod_io_mods",
    "pub fn count_xml_resources",
    "pub fn get_dlc_bundle_resource_index_key",
    "fn add_bundle_requests",
    "fn add_opaque_rs_blobs",
    "fn add_dlc_bundle_resources",
    "DLC Bundle Resource\\0",
    "precompiled.rsblob",
    "Finding installed files",
    "Reading bundle indexes",
):
    if contract not in index:
        raise SystemExit(f"FAIL: mod_file_index.rs is missing {contract!r}")

for contract in (
    "pub fn resolve_child_directory",
    "pub fn mod_script_base",
    "pub fn vanilla_script_base",
):
    if contract not in paths:
        raise SystemExit(f"FAIL: game_paths.rs is missing {contract!r}")

if "pub mod mod_file_index;" not in lib:
    raise SystemExit("FAIL: lib.rs does not export the Batch 061 module")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 61:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 061")

partial_counts = re.search(r"\*\*Partial source files:\*\* (\d+)", remaining)
if not partial_counts or int(partial_counts.group(1)) < 17:
    raise SystemExit("FAIL: REMAINING-port partial counts were not advanced")

mod_file_row = re.search(
    r"ModFileIndex\.cs` \| 1,200 \| Partial in batches? 06[12]", remaining)
if mod_file_row is None:
    raise SystemExit("FAIL: ModFileIndex source inventory row was not updated")

if "porting/batches/061.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 061")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 61:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-061.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 061 verifier")

for required in (
    "ModFileIndex.cs",
    "AddBundleRequests",
    "AddDlcBundleResources",
    "resolve_child_directory",
    "strings.list",
    "Eight Rust tests",
    "later porting tasks",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 061 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 061 static verification passed.")
print("Pinned ModFileIndex.cs, scan core API, case-insensitive folder shim, eight tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
