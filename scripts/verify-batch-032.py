#!/usr/bin/env python3
"""Static contract checks for the Batch 032 conflict-selection port."""
from pathlib import Path
import sys

ROOT = Path(__file__).resolve().parents[1]
CSHARP = ROOT / "src/WitcherScriptMerger.Engine/BlobMerging"
RUST = ROOT / "crates/smr-engine/src/blob_conflict_selection.rs"
LIB = ROOT / "crates/smr-engine/src/lib.rs"
STATUS = ROOT / "PORT_STATUS.md"
REMAINING = ROOT / "REMAINING-port.md"
BATCH = ROOT / "porting/batches/032.md"


def require(condition: bool, message: str) -> None:
    if not condition:
        print(f"FAIL: {message}", file=sys.stderr)
        raise SystemExit(1)
    print(f"OK: {message}")


selection_cs = (CSHARP / "BlobConflictSelection.cs").read_text(encoding="utf-8")
linked_cs = (CSHARP / "LinkedBlobMergeGroup.cs").read_text(encoding="utf-8")
rust = RUST.read_text(encoding="utf-8")
lib = LIB.read_text(encoding="utf-8")
status = STATUS.read_text(encoding="utf-8")
remaining = REMAINING.read_text(encoding="utf-8")
batch = BATCH.read_text(encoding="utf-8")

for symbol in (
    "CanMerge", "Readiness", "CanSelect", "IsUnchangedSource",
    "IsConventionalConflict", "IsConventionalSource", "ActiveSources",
    "Sources", "RequiredBlobSources", "CheckSelection", "Subset",
):
    require(symbol in selection_cs, f"C# selection contract contains {symbol}")

for symbol in (
    "SelectionKey", "OutputsFor", "PathsFor", "DisplayPaths", "HasFileSections",
    "LayoutKey", "Label", "Description", "MatchesFile", "Footprint", "Create",
):
    require(symbol in linked_cs, f"C# linked-group contract contains {symbol}")

for symbol in (
    "pub struct BlobConflictSource", "pub struct BlobConflictFile",
    "pub enum BlobConflictCategory", "pub struct LinkedBlobMergeGroup",
    "pub fn is_conventional_conflict", "pub fn required_blob_sources",
    "pub fn check_selection", "pub fn subset", "pub fn create",
    "pub fn selection_key", "pub fn display_paths", "pub fn paths_for",
    "pub fn layout_key", "pub fn matches_file", "fn wildcard_match",
    "fn relative_path", "fn is_content_precompiled_blob_path",
):
    require(symbol in rust, f"Rust implementation contains {symbol}")

require("pub mod blob_conflict_selection;" in lib, "module is exported")
require("LinkedBlobMergeGroup" in lib and "BlobConflictSelection" in lib, "public contracts are re-exported")
require(rust.count("#[test]") >= 20, "at least 20 regression tests are present")
require("Batch 032" in status and "57 of 252" in status, "port status records Batch 032 and updated source count")
require("BlobConflictSelection.cs" in remaining and "LinkedBlobMergeGroup.cs" in remaining, "remaining-file inventory records both ports")
require("Twenty regression tests" in batch, "batch note records regression-test coverage")

print("Batch 032 static verification passed. This does not replace cargo check/test or C# differential tests.")
