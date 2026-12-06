#!/usr/bin/env python3
"""Static contract checks for Batch 059 native process execution."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCE = "src/WitcherScriptMerger.Engine/Tools/ProcessRunner.cs"
manifest = (ROOT / "porting/csharp-reference.sha256").read_text(encoding="utf-8").splitlines()
expected = next((line.split()[0] for line in manifest if line.endswith("  " + REFERENCE)), None)
if expected is None:
    raise SystemExit(f"FAIL: C# reference is not pinned: {REFERENCE}")
actual = hashlib.sha256((ROOT / REFERENCE).read_bytes()).hexdigest()
if actual != expected:
    raise SystemExit(f"FAIL: pinned C# reference changed: {REFERENCE}")

runner = (ROOT / "crates/smr-engine/src/process_runner.rs").read_text(encoding="utf-8")
contracts = (ROOT / "crates/smr-engine/src/process_contracts.rs").read_text(encoding="utf-8")
lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/059.md").read_text(encoding="utf-8")

for contract in (
    "pub struct ProcessRunner",
    "pub trait ProcessRunnerService",
    "pub enum ProcessRunnerError",
    "pub fn run(",
    "Command::new(&request.file_name)",
    ".args(&request.arguments)",
    "stdout(Stdio::piped())",
    "stderr(Stdio::piped())",
    "ProcessOutputStream::StandardOutput",
    "ProcessOutputStream::StandardError",
    "read_line_compatible",
    "catch_unwind",
    "Duration::from_secs(5)",
    "Duration::from_secs(2)",
    "process_group(0)",
    "taskkill",
    "CREATE_NO_WINDOW",
    "ProcessRunCanceledError",
    "ProcessRunTimedOutError",
):
    if contract not in runner:
        raise SystemExit(f"FAIL: ProcessRunner is missing {contract!r}")
if "pub cancellation_token: CancellationToken" not in contracts:
    raise SystemExit("FAIL: canceled process error does not retain its cancellation token")
if len(re.findall(r"#\[test\]", runner)) < 15:
    raise SystemExit("FAIL: expected at least fifteen ProcessRunner regression tests")

for contract in (
    "pub mod process_runner;",
    "pub use process_runner::{ProcessRunner, ProcessRunnerError, ProcessRunnerService};",
    "pub use wscompiler_core::CancellationToken;",
):
    if contract not in lib:
        raise SystemExit(f"FAIL: lib.rs is missing {contract!r}")
if "ProcessRunner remains pending" in contracts:
    raise SystemExit("FAIL: process-contract module documentation still describes the runner as pending")
current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 59:
    raise SystemExit("FAIL: PORT_STATUS does not identify Batch 059")
status_counts = re.search(
    r"\*\*Complete C# source counterparts:\*\* (\d+) of 252", status)
remaining_ported = re.search(r"\*\*Ported source files:\*\* (\d+)", remaining)
if not status_counts or int(status_counts.group(1)) < 81:
    raise SystemExit("FAIL: PORT_STATUS source counts were not advanced")
if not remaining_ported or int(remaining_ported.group(1)) < 81:
    raise SystemExit("FAIL: REMAINING-port source counts were not advanced")
if "ProcessRunner.cs` | 288 | Ported in batch 059" not in remaining:
    raise SystemExit("FAIL: ProcessRunner source inventory row was not updated")
if "porting/batches/059.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 059")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 59:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-059.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 059 verifier")
for required in (
    "ProcessRunner.cs",
    "concurrent stdout/stderr",
    "process-tree termination",
    "partial output",
    "Fifteen Rust tests",
    "not been run",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 059 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
subprocess.run(["bash", "-n", str(ROOT / "scripts/verify-diff-csharp.sh")], check=True)
print("Batch 059 static verification passed.")
print("Pinned ProcessRunner.cs, native process lifecycle API, platform termination paths, fifteen tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
