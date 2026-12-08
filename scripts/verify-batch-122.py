#!/usr/bin/env python3
"""Static contract checks for Batch 122 decompiler differential validation."""
from __future__ import annotations

import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
cs_harness = (ROOT / "scripts/diff-csharp-harness/Harness.cs").read_text(encoding="utf-8")
rs_harness = (ROOT / "crates/smr-engine/examples/diff_harness.rs").read_text(encoding="utf-8")
csproj = (ROOT / "scripts/diff-csharp-harness/Harness.csproj").read_text(encoding="utf-8")
diff = (ROOT / "scripts/verify-diff-csharp.sh").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/122.md").read_text(encoding="utf-8")

if 'case "decompile":' not in cs_harness:
    raise SystemExit("FAIL: the C# harness has no decompile case")
if "BlobDecompiler" not in cs_harness:
    raise SystemExit("FAIL: the C# decompile case does not call BlobDecompiler")
if "WSCompiler.Core" not in csproj:
    raise SystemExit("FAIL: the harness project does not reference WSCompiler.Core")

for contract in (
    '"decompile" => {',
    "wscompiler_core::recovery::BlobDecompiler::recover(",
    "fn json_escape_dotnet(",
    "RecoveryRequirement::CompiledOutput => 1",
):
    if contract not in rs_harness:
        raise SystemExit(f"FAIL: the Rust harness is missing {contract!r}")

if 'decompile "$blob"' not in diff:
    raise SystemExit("FAIL: the differential suite does not run the decompile corpus")
if "Decompiler recovery corpus" not in diff:
    raise SystemExit("FAIL: the decompiler corpus banner is missing")

if not re.search(r"82 PASS|61 to 82", diff):
    if "82 PASS" not in batch:
        raise SystemExit("FAIL: the 82-check count is not recorded")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 122:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 122")

if "porting/batches/122.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 122")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 122:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-122.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 122 verifier")

for required in (
    "BlobDecompiler",
    "json_escape_dotnet",
    "82",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 122 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 122 static verification passed.")
print("The C#/Rust decompile modes, corpus wiring, docs and installer are present.")
print("This does not replace running scripts/verify-diff-csharp.sh with dotnet and cargo.")
