#!/usr/bin/env python3
"""Static contract checks for Batch 058 tool-job and bundle-resource contracts."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = (
    "src/WitcherScriptMerger.Engine/Tools/BundleResourceContracts.cs",
    "src/WitcherScriptMerger.Engine/Tools/ToolJobContext.cs",
    "src/WitcherScriptMerger.Engine/Tools/ProcessContracts.cs",
    "src/WitcherScriptMerger.Engine/Tools/RemasteredBundleFile.cs",
)
manifest = (ROOT / "porting/csharp-reference.sha256").read_text(encoding="utf-8").splitlines()
for reference in REFERENCES:
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

modules = {
    "tool_job": (ROOT / "crates/smr-engine/src/tool_job.rs").read_text(encoding="utf-8"),
    "process_contracts": (ROOT / "crates/smr-engine/src/process_contracts.rs").read_text(encoding="utf-8"),
    "bundle_resource_tool": (ROOT / "crates/smr-engine/src/bundle_resource_tool.rs").read_text(encoding="utf-8"),
}
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
bundle_file = (ROOT / "crates/smr-engine/src/bundle_file.rs").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/058.md").read_text(encoding="utf-8")

for contract in (
    "pub struct ToolJobContext",
    "pub fn create(",
    "pub fn build_environment(",
    "pub fn create_directory(",
    "pub fn ensure_path_inside_job(",
    "pub fn prepare_output_file(",
    "pub fn prepare_empty_directory(",
    "JavaIsolationPathContainsQuote",
    "TEMP",
    "USERPROFILE",
    "JAVA_TOOL_OPTIONS",
):
    if contract not in modules["tool_job"]:
        raise SystemExit(f"FAIL: ToolJobContext is missing {contract!r}")
if len(re.findall(r"#\[test\]", modules["tool_job"])) < 7:
    raise SystemExit("FAIL: expected at least seven ToolJobContext regression tests")

for contract in (
    "pub enum ProcessOutputStream",
    "pub struct ProcessOutputLine",
    "pub struct ProcessEnvironment",
    "pub struct ProcessRunRequest",
    "pub struct ProcessRunResult",
    "pub struct ProcessRunCanceledError",
    "pub struct ProcessRunTimedOutError",
    "pub fn succeeded(",
    "pub fn combined_output(",
    "eq_ignore_ascii_case",
):
    if contract not in modules["process_contracts"]:
        raise SystemExit(f"FAIL: process contracts are missing {contract!r}")
if len(re.findall(r"#\[test\]", modules["process_contracts"])) < 5:
    raise SystemExit("FAIL: expected at least four process-contract regression tests")

for contract in (
    "pub trait BundleResourceTool",
    "pub trait VanillaBundleResourceLocator",
    "pub struct RemasteredBundleResourceTool",
    "pub struct ToolCancellationToken",
    "ensure_path_inside_job",
    "bundle_file::list_paths",
    "bundle_file::extract_resource",
    "check_cancellation",
):
    if contract not in modules["bundle_resource_tool"]:
        raise SystemExit(f"FAIL: bundle resource adapter is missing {contract!r}")
if len(re.findall(r"#\[test\]", modules["bundle_resource_tool"])) < 3:
    raise SystemExit("FAIL: expected at least three bundle-resource adapter regression tests")
if "resource_path.replace('\\\\', &native_separator)" not in bundle_file:
    raise SystemExit("FAIL: bundle extraction does not translate Windows resource separators for the host")
if 'output_root.join("content").join("scripts").join("a.ws")' not in bundle_file:
    raise SystemExit("FAIL: nested bundle extraction path regression assertion is missing")

for contract in (
    "pub mod bundle_resource_tool;",
    "pub mod process_contracts;",
    "pub mod tool_job;",
    "BundleResourceTool, BundleResourceToolError, RemasteredBundleResourceTool",
    "ProcessEnvironment, ProcessOutputLine, ProcessOutputStream",
    "ProcessRunCanceledError, ProcessRunRequest, ProcessRunResult, ProcessRunTimedOutError",
    "ToolJobContext, ToolJobContextError",
):
    if contract not in lib:
        raise SystemExit(f"FAIL: lib.rs is missing Batch 058 export {contract!r}")
if "scripts/verify-batch-058.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 058 verifier")
current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if current_batch is None or int(current_batch.group(1)) < 58:
    raise SystemExit("FAIL: PORT_STATUS does not identify Batch 058 or a later batch")
for entry in (
    "BundleResourceContracts.cs` | 32 | Ported in batch 058",
    "ProcessContracts.cs` | 119 | Ported in batch 058",
    "ToolJobContext.cs` | 182 | Ported in batch 058",
    "RemasteredBundleFile.cs` | 299 | Ported in batches 056 and 058",
):
    if entry not in remaining:
        raise SystemExit(f"FAIL: remaining-port inventory is missing {entry!r}")
status_counts = re.search(r"\*\*Complete C# source counterparts:\*\* (\d+) of 252\. \*\*Partial counterparts:\*\* (\d+)\. \*\*Not yet ported:\*\* (\d+)", status)
remaining_counts = re.search(r"\*\*Ported source files:\*\* (\d+).*?\*\*Partial source files:\*\* (\d+).*?\*\*Not-yet-ported source files:\*\* (\d+)", remaining, re.S)
if status_counts is None or remaining_counts is None:
    raise SystemExit("FAIL: source coverage counts are missing")
if tuple(map(int, status_counts.groups())) != tuple(map(int, remaining_counts.groups())):
    raise SystemExit("FAIL: PORT_STATUS and REMAINING-port source counts differ")
if int(status_counts.group(1)) < 80 or sum(map(int, status_counts.groups())) != 252:
    raise SystemExit("FAIL: source coverage counts do not include Batch 058 or sum to 252")
if "porting/batches/058.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 058")
if "porting/batches/001.md` through `porting/batches/" not in porting:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
for required in (
    "ToolJobContext",
    "ProcessContracts",
    "BundleResourceContracts",
    "case-insensitive",
    "job directory",
    "cancellation",
    "ProcessRunner remains pending",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 058 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
subprocess.run(["bash", "-n", str(ROOT / "scripts/verify-diff-csharp.sh")], check=True)
print("Batch 058 static verification passed.")
print("Pinned C# contracts, Rust job/process/resource APIs, 15 regression tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
