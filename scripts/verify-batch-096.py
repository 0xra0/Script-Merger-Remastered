#!/usr/bin/env python3
"""Static contract checks for Batch 096 vanilla bundle index."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger.Engine/Tools/VanillaBundleIndex.cs": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

index = (ROOT / "crates/smr-engine/src/vanilla_bundle_index.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/096.md").read_text(encoding="utf-8")

for contract in (
    "pub struct VanillaBundleIndex",
    "struct BundleFingerprint",
    "struct VanillaBundleCache",
    "struct VanillaBundleCacheEntry",
    "fn matches(",
    "fn update(",
    "fn normalize(",
    "pub fn find_bundle(",
    "fn search_bundles(",
    "fn load_current_cache(",
    "fn refresh_entry(",
    "fn load_cache(",
    "fn save_cache(",
    "fn compute_fingerprint(",
    "fn get_sample_offsets(",
    "pub fn is_indexable_resource(",
    "pub fn normalize_directory(",
    "pub fn discover_bundle_groups(",
    "impl VanillaBundleResourceLocator for VanillaBundleIndex",
    "const CACHE_FORMAT_VERSION: i32 = 2",
    "const SAMPLE_SIZE: usize = 64 * 1024",
    "const DOTNET_TICKS_AT_UNIX_EPOCH",
    "fn system_time_to_ticks(",
    'bundle_file::normalize_resource_path',
    'official_game_content::discover_bundle_groups',
    'merge_build::hex_digest',
):
    if contract not in index:
        raise SystemExit(f"FAIL: vanilla_bundle_index.rs is missing {contract!r}")

for message in (
    "A vanilla bundle-index cache path is required.",
    "The vanilla bundle locator only accepts mergeable text resources.",
    "The Witcher 3 game directory does not exist: ",
    "A game directory is required.",
    "The vanilla bundle disappeared while it was being indexed.",
):
    if message not in index:
        raise SystemExit(f"FAIL: vanilla_bundle_index.rs is missing the C# message {message!r}")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 96:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 096")

for row, marker in (
    (r"Tools/VanillaBundleIndex\\.cs` \\| 436 \\| (Ported in batch 096)", "VanillaBundleIndex"),
):
    if not re.search(row, remaining):
        raise SystemExit(f"FAIL: {marker} inventory row was not updated")

if "porting/batches/096.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 096")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 96:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-096.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 096 verifier")

for required in (
    "VanillaBundleIndex",
    "VanillaBundleCacheEntry",
    "get_sample_offsets",
    "compute_fingerprint",
    "is_indexable_resource",
    "File.Replace",
    "1128",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 096 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 096 static verification passed.")
print("Pinned references, index APIs, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
