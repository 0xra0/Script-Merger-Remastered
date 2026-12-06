#!/usr/bin/env python3
"""Static checks for the Batch 033 C# differential-validation harness."""
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
script = (ROOT / "scripts/verify-diff-csharp.sh").read_text()
cs = (ROOT / "scripts/diff-csharp-harness/Harness.cs").read_text()
rs = (ROOT / "crates/smr-engine/examples/diff_harness.rs").read_text()
status = (ROOT / "PORT_STATUS.md").read_text()

for mode in ("inventory-xml", "discovery", "baseline-entries"):
    assert mode in cs, f"C# harness is missing {mode} mode"
    assert mode in rs, f"Rust harness is missing {mode} mode"
for item in (
    "run_compiler_case basic",
    "run_compiler_case complex",
    "run_compiler_case broken",
    "inventory/sample bytes",
    "inventory/edge bytes",
    'compare "discovery"',
    'compare "baseline fingerprint"',
):
    assert item in script, f"differential script is missing {item}"
assert "Batch 033 adds the first executable C# differential validation" in status

print("Batch 033 differential-harness static verification passed.")
print("The recorded eleven runtime comparisons are not rerun by this static check.")
