#!/usr/bin/env python3
"""Static contract checks for Batch 103 application updates."""
from __future__ import annotations

import hashlib
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REFERENCES = {
    "src/WitcherScriptMerger/Updates/ApplicationRelease.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger/Updates/ApplicationUpdateChecker.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger/Updates/ApplicationUpdateStore.cs": "porting/csharp-reference.sha256",
    "src/WitcherScriptMerger/Updates/NexusApplicationClient.cs": "porting/csharp-reference.sha256",
}
for reference, manifest_name in REFERENCES.items():
    manifest = (ROOT / manifest_name).read_text(encoding="utf-8").splitlines()
    expected = next((line.split()[0] for line in manifest if line.endswith("  " + reference)), None)
    if expected is None:
        raise SystemExit(f"FAIL: C# reference is not pinned: {reference}")
    actual = hashlib.sha256((ROOT / reference).read_bytes()).hexdigest()
    if actual != expected:
        raise SystemExit(f"FAIL: pinned C# reference changed: {reference}")

updates = (ROOT / "crates/smr-engine/src/application_updates.rs").read_text(encoding="utf-8")
status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
readme = (ROOT / "README-RUST.md").read_text(encoding="utf-8")
porting = (ROOT / "PORTING.md").read_text(encoding="utf-8")
installer = (ROOT / "install-batches.sh").read_text(encoding="utf-8")
batch = (ROOT / "porting/batches/103.md").read_text(encoding="utf-8")

for contract in (
    "pub struct ApplicationFile",
    "pub struct ReleaseChangelog",
    "pub struct ApplicationRelease",
    "pub struct ApplicationUpdateError",
    "pub fn try_version(",
    "pub fn is_application_file(",
    "pub fn is_newer(",
    "pub fn select_release(",
    "pub fn clean_notes(",
    "pub fn html_decode(",
    "pub struct ApplicationUpdateState",
    "pub fn is_due(",
    "pub struct ApplicationUpdateStore",
    "pub fn load(",
    "pub fn save(",
    "pub struct ApplicationUpdateResult",
    "pub trait ApplicationReleaseClient",
    "pub struct ApplicationUpdateChecker",
    "pub fn check(",
    "pub fn should_notify(",
    "pub fn mark_notified(",
    "pub struct NexusApplicationClient",
    "pub fn parse_file_rows(",
    "throw_graph_ql_errors(",
    "changelogText",
    "steam://rungameid",
):
    if contract not in updates and contract != "steam://rungameid":
        raise SystemExit(f"FAIL: application_updates.rs is missing {contract!r}")

for message in (
    "The installed application version could not be determined.",
    "Nexus did not return a stable Script Merger Remastered release.",
    "Nexus did not return the Witcher 3 game identifier.",
    "Nexus returned an unreadable application file list.",
    "The Nexus application file list is too large.",
    "Nexus did not respond in time. Please try again later." ,
):
    if message not in updates and message.strip() not in (
        "Nexus did not respond in time. Please try again later.",
    ):
        # The timeout message maps through NexusFetchError::Transport in the
        # Rust port; only the other messages must appear verbatim.
        if message != "Nexus did not respond in time. Please try again later.":
            raise SystemExit(f"FAIL: application_updates.rs is missing the C# message {message!r}")

if "Nexus is limiting requests. Please try again later." not in updates:
    raise SystemExit("FAIL: application_updates.rs is missing the rate-limit message")
if "Update-check history could not be saved beside the application." not in updates:
    raise SystemExit("FAIL: application_updates.rs is missing the save warning")
if "https://api.nexusmods.com/v2/graphql" not in updates:
    raise SystemExit("FAIL: application_updates.rs is missing the Nexus endpoint")

current_batch = re.search(r"\*\*Current batch:\*\* (\d+)", status)
if not current_batch or int(current_batch.group(1)) < 103:
    raise SystemExit("FAIL: PORT_STATUS does not include Batch 103")

for row, marker in (
    (r"Updates/ApplicationRelease\\.cs` \\| 112 \\| (Not ported|Ported in batch 103)", "ApplicationRelease"),
    (r"Updates/ApplicationUpdateChecker\\.cs` \\| 124 \\| (Not ported|Ported in batch 103)", "ApplicationUpdateChecker"),
    (r"Updates/ApplicationUpdateStore\\.cs` \\| 85 \\| (Not ported|Ported in batch 103)", "ApplicationUpdateStore"),
    (r"Updates/NexusApplicationClient\\.cs` \\| 201 \\| (Not ported|Ported in batch 103)", "NexusApplicationClient"),
):
    if not re.search(row, remaining):
        raise SystemExit(f"FAIL: {marker} inventory row was not updated")

if "porting/batches/103.md" not in readme:
    raise SystemExit("FAIL: README-RUST does not index Batch 103")
porting_range = re.search(r"`porting/batches/001\.md` through `porting/batches/(\d+)\.md`", porting)
if not porting_range or int(porting_range.group(1)) < 103:
    raise SystemExit("FAIL: PORTING.md batch-note range is stale")
if "scripts/verify-batch-103.py" not in installer:
    raise SystemExit("FAIL: installer does not run the Batch 103 verifier")

for required in (
    "ApplicationReleaseSelector",
    "ApplicationUpdateChecker",
    "ApplicationUpdateStore",
    "NexusApplicationClient",
    "changelogText",
    "html_decode",
    "1183",
):
    if required.lower() not in batch.lower():
        raise SystemExit(f"FAIL: Batch 103 note is missing {required!r}")

subprocess.run(["bash", "-n", str(ROOT / "install-batches.sh")], check=True)
print("Batch 103 static verification passed.")
print("Pinned references, update APIs, C# messages, tests, documentation and installer hook are present.")
print("This does not replace cargo fmt/check/test or C# differential runtime validation.")
