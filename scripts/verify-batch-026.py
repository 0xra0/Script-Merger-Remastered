#!/usr/bin/env python3
"""Static source-contract checks for Batch 026; not a Rust compiler substitute."""
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
cache = (ROOT / "crates/smr-engine/src/blob_merge_check_cache.rs").read_text(encoding="utf-8")
engine_lib = (ROOT / "crates/smr-engine/src/lib.rs").read_text(encoding="utf-8")
plan_persistence = (ROOT / "crates/smr-engine/src/merge_plan_persistence.rs").read_text(encoding="utf-8")
csharp = (ROOT / "src/WitcherScriptMerger.Engine/BlobMerging/BlobMergeCheckCache.cs").read_text(encoding="utf-8")
loaded = (ROOT / "src/WitcherScriptMerger.Engine/BlobMerging/LoadedBlobMerge.cs").read_text(encoding="utf-8")

for contract in [
    "pub struct DeferredText",
    "pub struct BlobMergeReadiness",
    "pub struct SavedBlobMergeSource",
    "pub struct SavedBlobMergeScope",
    "pub struct SavedBlobMergeChecks",
    "pub struct BlobMergeCheckValidationContext",
    "pub struct BlobMergeCheckCache",
    "pub struct BlobMergeCheckCacheStats",
    "pub fn matches_global(",
    "pub fn filter(",
    "pub fn is_structurally_valid(",
    "pub fn includes(",
    "CACHE_VERSION: u32 = 1",
    "MAXIMUM_CACHE_BYTES: usize = 32 * 1024 * 1024",
    "hash_bytes(envelope.payload.as_bytes())",
    "inventory_update_interrupted",
    "managed_inventory_fingerprint",
    "settings_fingerprints",
    "inventory_fingerprints",
    "placement_fingerprint",
    "output_presence",
    "changed_facts.as_ref()",
    "facts_relevant",
    "source.is_mod_io && !source.state_known",
    "safe_path(&current.mods_directory, relative)",
    "verify_inputs",
    "fs::rename(&temporary, &self.file_path)",
]:
    assert contract in cache, f"missing BlobMergeCheckCache contract: {contract}"

for contract in [
    "pub struct ChangedSourceFacts",
    "pub struct CurrentPlanSource",
]:
    assert contract in plan_persistence, f"missing shared scan observation contract: {contract}"

for contract in [
    "pub mod blob_merge_check_cache;",
    "BlobMergeCheckCache",
    "BlobMergeReadiness",
    "SavedBlobMergeChecks",
    "SavedBlobMergeScope",
]:
    assert contract in engine_lib, f"missing public engine export: {contract}"

assert "record SavedBlobMergeChecks" in csharp
assert "RelevantChange" in csharp and "ScopeFingerprint" in csharp
assert "ManagedInventoryFingerprint" in csharp and "InventoryFingerprint" in csharp
assert "record BlobMergeSource" in loaded and "record LoadedBlobMerge" in loaded
assert cache.count("#[test]") == 12, "expected twelve Batch 026 regression tests"

status = (ROOT / "PORT_STATUS.md").read_text(encoding="utf-8")
remaining = (ROOT / "REMAINING-port.md").read_text(encoding="utf-8")
note = (ROOT / "porting/batches/026.md").read_text(encoding="utf-8")
assert "Current batch:** 027" in status
assert "Partial counterparts:** 9" in status
assert "Not yet ported:** 194" in status
assert "Partial source files:** 9" in remaining
assert "Not-yet-ported source files:** 194" in remaining
assert "Partial in batch 026" in remaining
assert "Batch 026" in note

# Lightweight Rust delimiter validation. This does not replace rustc/cargo.
def check_delimiters(source: str, label: str) -> None:
    stack = []
    state = "code"
    block_depth = 0
    pairs = {")": "(", "]": "[", "}": "{"}
    i = 0
    line = 1
    while i < len(source):
        ch = source[i]
        nxt = source[i + 1] if i + 1 < len(source) else ""
        if ch == "\n":
            line += 1
        if state == "code":
            if ch == "/" and nxt == "/":
                state = "line"
                i += 2
                continue
            if ch == "/" and nxt == "*":
                state = "block"
                block_depth = 1
                i += 2
                continue
            if ch == '"':
                state = "string"
                i += 1
                continue
            if ch == "'":
                if nxt and (nxt.isalpha() or nxt == "_"):
                    end = i + 2
                    while end < len(source) and (source[end].isalnum() or source[end] == "_"):
                        end += 1
                    if end >= len(source) or source[end] != "'":
                        i = end
                        continue
                state = "char"
                i += 1
                continue
            if ch in "([{":
                stack.append((ch, line))
            elif ch in ")]}":
                assert stack and stack[-1][0] == pairs[ch], f"{label}: unmatched {ch} at line {line}"
                stack.pop()
        elif state == "line":
            if ch == "\n":
                state = "code"
        elif state == "block":
            if ch == "/" and nxt == "*":
                block_depth += 1
                i += 2
                continue
            if ch == "*" and nxt == "/":
                block_depth -= 1
                i += 2
                if block_depth == 0:
                    state = "code"
                continue
        elif state in ("string", "char"):
            if ch == "\\":
                i += 2
                continue
            if (state == "string" and ch == '"') or (state == "char" and ch == "'"):
                state = "code"
        i += 1
    assert not stack, f"{label}: unclosed delimiters: {stack[-5:]}"
    assert state in ("code", "line"), f"{label}: unterminated lexical state {state}"

for path in [
    ROOT / "crates/smr-engine/src/blob_merge_check_cache.rs",
    ROOT / "crates/smr-engine/src/lib.rs",
    ROOT / "crates/smr-engine/src/merge_plan_persistence.rs",
]:
    check_delimiters(path.read_text(encoding="utf-8"), path.name)

print("Batch 026 static verification passed: readiness contracts, bounded integrity-checked persistence, per-selection invalidation, output safety and fail-closed changed-source handling are represented. Cargo compilation and C# differential tests remain outstanding.")
