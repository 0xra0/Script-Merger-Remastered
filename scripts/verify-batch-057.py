#!/usr/bin/env python3
"""Static contract checks for Batch 057 bundle listing cache and scan coordinator."""
from __future__ import annotations

import hashlib
import re
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = (
    "src/WitcherScriptMerger.Engine/FileIndex/BundleListingCache.cs",
    "src/WitcherScriptMerger.Engine/FileIndex/BundleScanCoordinator.cs",
)
manifest = (ROOT / "porting/csharp-reference.sha256").read_text(encoding="utf-8").splitlines()
for reference in REFERENCES:
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

module = (ROOT / "crates/smr-engine/src/bundle_scan.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
cs_harness = (ROOT / "scripts/diff-csharp-harness/Harness.cs").read_text(encoding="utf-8")
rs_harness = (ROOT / "crates/smr-engine/examples/diff_harness.rs").read_text(encoding="utf-8")
diff_script = (ROOT / "scripts/verify-diff-csharp.sh").read_text(encoding="utf-8")
fixture_script = ROOT / "scripts/diff-csharp-harness/make-bundle-fixture.py"
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/057.md").read_text(encoding="utf-8")

for contract in (
    "CACHE_SCHEMA_VERSION: i32 = 4",
    "SCRIPT-MERGER-REMASTERED-BUNDLE-304-320-V3",
    "pub struct BundleListingCache",
    "pub fn with_tool_files(",
    "fn inspect_listing_identity(",
    "read_index_from(stream",
    "pub struct BundleScanRequest",
    "pub struct BundleScanResult",
    "pub struct BundleScanCoordinator",
    "DEFAULT_WORKER_COUNT: usize = 4",
    "pub fn with_worker_count(",
    "pub fn scan<F, E>(",
    "resource table",
    "replace_file(",
):
    if contract not in module:
        raise SystemExit(f"FAIL: Rust bundle-scan implementation is missing {contract!r}")
if len(re.findall(r"#\[test\]", module)) < 8:
    raise SystemExit("FAIL: expected at least eight bundle-cache/scanner regression tests")
for contract in (
    "pub mod bundle_scan;",
    "BundleListingCache, BundleListingCacheError, BundleListingCacheResult",
    "BundleScanCoordinator",
    "BundleScanError",
    "BundleScanRequest",
    "BundleScanResult",
):
    if contract not in lib:
        raise SystemExit(f"FAIL: lib.rs is missing bundle-scan export {contract!r}")
if 'case "bundle-listing-cache"' not in cs_harness:
    raise SystemExit("FAIL: C# bundle-listing-cache differential mode is missing")
if '"bundle-listing-cache" =>' not in rs_harness:
    raise SystemExit("FAIL: Rust bundle-listing-cache differential mode is missing")
if "bundle-cache/$bundle_name C# entry read by Rust" not in diff_script or "bundle-cache/$bundle_name Rust entry read by C#" not in diff_script:
    raise SystemExit("FAIL: differential script does not test cache interoperability in both directions")
if "legacy.bundle" not in fixture_script.read_text(encoding="utf-8"):
    raise SystemExit("FAIL: fixture generator does not include the non-POTATO fallback bundle")
if "scripts/verify-batch-057.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 057 verifier")
current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if current_batch is None or int(current_batch.group(1)) < 57:
    raise SystemExit("FAIL: PORT_STATUS does not identify Batch 057 or a later batch")
if "BundleListingCache.cs` | 328 | Ported in batch 057" not in remaining:
    raise SystemExit("FAIL: remaining-port inventory does not identify the cache port")
if "BundleScanCoordinator.cs` | 83 | Ported in batch 057" not in remaining:
    raise SystemExit("FAIL: remaining-port inventory does not identify the scanner port")
if "porting/batches/057.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 057")
if "porting/batches/001.md` through `porting/batches/" not in porting:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
for required in (
    "schema-4",
    "POTATO70",
    "full-file SHA-256",
    "ToolFingerprint",
    "request-list order",
    "differential",
    "runtime tests",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 057 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
subprocess.run(["bash", "-n", str(ROOT / "scripts/verify-diff-csharp.sh")], check=True)
subprocess.run(["python3", "-m", "py_compile", str(fixture_script)], check=True)
with tempfile.TemporaryDirectory(prefix="smr-bundle-cache-fixture-check-") as temporary:
    subprocess.run(["python3", str(fixture_script), temporary], check=True)
    fixture_root = Path(temporary)
    legacy = fixture_root / "legacy.bundle"
    if not legacy.is_file() or legacy.read_bytes() != b"legacy bundle listing fallback\r\n":
        raise SystemExit("FAIL: non-POTATO fallback fixture is missing or changed")
    bundle = (fixture_root / "potato304.bundle").read_bytes()
    if bundle[:8] != b"POTATO70":
        raise SystemExit("FAIL: native cache fixture has an invalid POTATO70 signature")
    table_size = int.from_bytes(bundle[16:20], "little")
    if table_size == 0 or 32 + table_size > len(bundle):
        raise SystemExit("FAIL: native cache fixture has an invalid resource table")

print("Batch 057 static verification passed.")
print("Pinned C# cache/scanner references, eight Rust regression tests, cache interoperability modes, fixtures, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or running scripts/verify-diff-csharp.sh with dotnet and cargo.")
