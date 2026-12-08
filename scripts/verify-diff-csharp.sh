#!/usr/bin/env bash
# Differential validation of the Rust port against the C# reference.
#
# Compares, byte-for-byte or line-for-line:
#   1. compiler compile/check results and .rsblob output for fixed corpora
#   2. MergeInventory XML serialization (XmlSerializer-shaped output)
#   3. unregistered merge-output discovery
#   4. vanilla-baseline fingerprinting (System.Text.Json entry bytes)
#   5. token-based WitcherScript symbol/member extraction
#   6. fast .rsblob symbol/dependency extraction
#   7. schema-5 compiled-symbol cache interoperability in both directions
#   8. XML equipment-variant category and interaction analysis
#   9. XML item definition/extension load-order diagnostics
#  10. XML override winner and pairwise equipment-rule policy resolution
#  11. XML override resource parsing, parameter/tag canonicalization and equipment-rule projection
#  12. XML per-mod declaration aggregation and equipment-section semantics
#
# Requirements: dotnet SDK (8+), cargo. Run from the repository root or anywhere.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

echo "== Building C# reference =="
dotnet build src/WSCompiler.Cli/WSCompiler.Cli.csproj -c Release -v q -nologo >/dev/null
dotnet build src/WitcherScriptMerger.Engine/WitcherScriptMerger.Engine.csproj -c Release -v q -nologo -p:EnableRsBlobSemanticAnalysis=true >/dev/null

echo "== Building C# differential harness =="
(cd scripts/diff-csharp-harness && dotnet build -c Release -v q -nologo >/dev/null)
cs_harness() {
	dotnet exec --roll-forward LatestMajor \
		scripts/diff-csharp-harness/bin/Release/net8.0/Harness.dll "$@"
}

echo "== Building Rust differential harness =="
cargo build -q -p smr-engine --example diff_harness
rs_harness() {
	./target/debug/examples/diff_harness "$@"
}

fail=0
compare() {
	local label="$1" expected="$2" actual="$3"
	if diff -q "$expected" "$actual" >/dev/null; then
		echo "PASS  $label"
	else
		echo "FAIL  $label"
		diff "$expected" "$actual" | head -20
		fail=1
	fi
}

run_compiler_case() {
	local label="$1" scripts="$2" vanilla="$3"
	mkdir -p "$work/cs-$label" "$work/rs-$label"
	cs_out="$( (cd src/WSCompiler.Cli/bin/Release/net8.0 && ./WSCompiler compile \
		--scripts "$scripts" --vanilla "$vanilla" --out "$work/cs-$label" --json) )" || true
	rs_out="$(cargo run -q -p wscompiler-cli -- compile \
		--scripts "$scripts" --vanilla "$vanilla" --out "$work/rs-$label" --json)" || true
	# Compare with the timing and output-path fields removed; everything else
	# must match.
	python3 - "$cs_out" "$rs_out" <<'EOF'
import json, sys
left = json.loads(sys.argv[1]); right = json.loads(sys.argv[2])
left.pop("seconds", None); right.pop("seconds", None)
left.pop("output", None); right.pop("output", None)
sys.exit(0 if left == right else 1)
EOF
	if [ $? -eq 0 ]; then echo "PASS  compile/$label (JSON result)"; else echo "FAIL  compile/$label (JSON result)"; fail=1; fi
	if [ -f "$work/cs-$label/precompiled.rsblob" ] || [ -f "$work/rs-$label/precompiled.rsblob" ]; then
		if cmp -s "$work/cs-$label/precompiled.rsblob" "$work/rs-$label/precompiled.rsblob"; then
			echo "PASS  compile/$label (.rsblob bytes)"
		else
			echo "FAIL  compile/$label (.rsblob bytes)"
			fail=1
		fi
	fi
}

fixtures="$work/fixtures"
mkdir -p "$fixtures/vanilla" "$fixtures/scripts1" "$fixtures/scripts2"

cat > "$fixtures/vanilla/base.ws" <<'EOF'
class W3DamageProcessor
{
}
EOF

cat > "$fixtures/scripts1/a.ws" <<'EOF'
enum EArmorStyle
{
	Light = 0,
	Heavy = 1,
	Medium = 2,
}

class W3TestComponent extends W3DamageProcessor
{
	public var style : EArmorStyle;
	public var flags : int;
	public var label : string;
	public var amount : float;
	defaults
	{
		style = 'Heavy';
		flags = 2;
		label = "test";
		amount = 2.5;
	}

	function GetAmount() : float
	{
		return amount;
	}

	function Add(a : int, b : int) : int
	{
		var result : int;
		result = a + b * 2 - 1;
		if (result > 10)
		{
			return result;
		}
		else if (result > 5)
		{
			return result + 1;
		}
		return 0;
	}

	timer function OnTimer()
	{
		amount += 1.5;
	}
}

function GlobalHelper(x : int) : int
{
	return x;
}
EOF

cp "$root/scripts/diff-csharp-harness/fixtures/complex.ws" "$fixtures/scripts2/c.ws" 2>/dev/null || true
cp "$root/scripts/diff-csharp-harness/fixtures/mixed.ws" "$fixtures/scripts2/d.ws" 2>/dev/null || true

run_compiler_case basic "$fixtures/scripts1" "$fixtures/vanilla"
run_compiler_case complex "$fixtures/scripts2" "$fixtures/vanilla"

mkdir -p "$fixtures/bad"
cp "$root/scripts/diff-csharp-harness/fixtures/broken-a.ws" "$fixtures/bad/e1.ws"
cp "$root/scripts/diff-csharp-harness/fixtures/broken-b.ws" "$fixtures/bad/e2.ws"
run_compiler_case broken "$fixtures/bad" "$fixtures/vanilla"

# The real-installation corpus: the vanilla scripts tree of a REDkit
# installation plus mods from the Remastered installation. Both paths
# come from the environment so machines without the games skip the cases.
redkit_vanilla="${REDKIT_SCRIPTS:-/mnt/sata/Games/The Witcher 3 REDkit/r4data/scripts}"
remastered_mods="${REMASTERED_MODS:-/mnt/ssd/Games/The Witcher 3 Wild Hunt Remastered/game/game/mods}"
if [ -d "$redkit_vanilla" ] && [ -d "$remastered_mods" ]; then
	echo "== Real-installation compiler corpus (REDkit vanilla + Remastered mods) =="
	for mod in modzzz_sharedutils modMCME_Remastered modbrothersinarms; do
		if [ -d "$remastered_mods/$mod/content/scripts" ]; then
			run_compiler_case "redkit-$mod" "$remastered_mods/$mod/content/scripts" "$redkit_vanilla"
		fi
	done
	if [ -n "${REDKIT_COMPILE_FULL_TREE:-}" ]; then
		run_compiler_case "redkit-full-vanilla-tree" "$redkit_vanilla" "$redkit_vanilla"
	fi

	# Decompiler corpus: recover every installed mod blob with both
	# implementations and compare the recovered source byte for byte.
	echo "== Decompiler recovery corpus =="
	for blob in "$remastered_mods"/*/content/precompiled.rsblob; do
		[ -f "$blob" ] || continue
		label="$(basename "$(dirname "$(dirname "$blob")")")"
		cs_harness decompile "$blob" "$redkit_vanilla" "$work/cs-decompile-$label.json" > "$work/cs-decompile-$label.sha"
		rs_harness decompile "$blob" "$redkit_vanilla" "$work/rs-decompile-$label.json" > "$work/rs-decompile-$label.sha"
		compare "decompile/$label" "$work/cs-decompile-$label.sha" "$work/rs-decompile-$label.sha"
	done
fi

echo "== Inventory XML serialization =="
cp scripts/diff-csharp-harness/fixtures/sample-inventory.xml "$work/sample.xml"
cp scripts/diff-csharp-harness/fixtures/edge-inventory.xml "$work/edge.xml"
cs_harness inventory-xml "$work/sample.xml" "$work/cs-sample-out.xml" > "$work/cs-sample.sha"
rs_harness inventory-xml "$work/sample.xml" "$work/rs-sample-out.xml" > "$work/rs-sample.sha"
compare "inventory/sample" "$work/cs-sample.sha" "$work/rs-sample.sha"
compare "inventory/sample bytes" "$work/cs-sample-out.xml" "$work/rs-sample-out.xml"
cs_harness inventory-xml "$work/edge.xml" "$work/cs-edge-out.xml" > "$work/cs-edge.sha"
rs_harness inventory-xml "$work/edge.xml" "$work/rs-edge-out.xml" > "$work/rs-edge.sha"
compare "inventory/edge" "$work/cs-edge.sha" "$work/rs-edge.sha"
compare "inventory/edge bytes" "$work/cs-edge-out.xml" "$work/rs-edge-out.xml"

echo "== Unregistered-output discovery =="
mods="$work/mods"
mkdir -p "$mods/modConfigured/content/scripts" "$mods/modzzSMR_MergedCompiled/content" "$mods/modUnrelated/content"
echo owned > "$mods/modConfigured/content/scripts/owned.ws"
echo orphan > "$mods/modConfigured/content/scripts/orphan.ws"
echo xml > "$mods/modConfigured/content/extra.xml"
echo ignore > "$mods/modConfigured/content/readme.txt"
echo blob > "$mods/modzzSMR_MergedCompiled/content/precompiled.rsblob"
echo ignore > "$mods/modUnrelated/content/not-scanned.ws"
cs_harness discovery "$mods" modConfigured "$work/sample.xml" > "$work/disc-cs.txt"
rs_harness discovery "$mods" modConfigured "$work/sample.xml" > "$work/disc-rs.txt"
compare "discovery" "$work/disc-cs.txt" "$work/disc-rs.txt"

echo "== ModFile path classification and mod-name extraction =="
cs_harness mod-file-paths "$work/mod-file-paths-cs.json" > "$work/mod-file-paths-cs.sha"
rs_harness mod-file-paths "$work/mod-file-paths-rs.json" > "$work/mod-file-paths-rs.sha"
compare "ModFile path helper JSON" "$work/mod-file-paths-cs.json" "$work/mod-file-paths-rs.json"
compare "ModFile path helper SHA-256" "$work/mod-file-paths-cs.sha" "$work/mod-file-paths-rs.sha"

echo "== File-index category metadata =="
cs_harness category-metadata "$work/category-metadata-cs.json" > "$work/category-metadata-cs.sha"
rs_harness category-metadata "$work/category-metadata-rs.json" > "$work/category-metadata-rs.sha"
compare "file-index category metadata JSON" "$work/category-metadata-cs.json" "$work/category-metadata-rs.json"
compare "file-index category metadata SHA-256" "$work/category-metadata-cs.sha" "$work/category-metadata-rs.sha"

echo "== XML equipment-variant interaction analysis =="
cs_harness xml-equipment-variants "$work/xml-equipment-variants-cs.json" > "$work/xml-equipment-variants-cs.sha"
rs_harness xml-equipment-variants "$work/xml-equipment-variants-rs.json" > "$work/xml-equipment-variants-rs.sha"
compare "XML equipment-variant analysis JSON" "$work/xml-equipment-variants-cs.json" "$work/xml-equipment-variants-rs.json"
compare "XML equipment-variant analysis SHA-256" "$work/xml-equipment-variants-cs.sha" "$work/xml-equipment-variants-rs.sha"

echo "== XML definition-order diagnostics =="
cs_harness xml-definition-order-diagnostics "$work/xml-definition-order-cs.json" > "$work/xml-definition-order-cs.sha"
rs_harness xml-definition-order-diagnostics "$work/xml-definition-order-rs.json" > "$work/xml-definition-order-rs.sha"
compare "XML definition-order diagnostics JSON" "$work/xml-definition-order-cs.json" "$work/xml-definition-order-rs.json"
compare "XML definition-order diagnostics SHA-256" "$work/xml-definition-order-cs.sha" "$work/xml-definition-order-rs.sha"

echo "== XML override load-order policy resolution =="
cs_harness xml-override-policy "$work/xml-override-policy-cs.json" > "$work/xml-override-policy-cs.sha"
rs_harness xml-override-policy "$work/xml-override-policy-rs.json" > "$work/xml-override-policy-rs.sha"
compare "XML override policy JSON" "$work/xml-override-policy-cs.json" "$work/xml-override-policy-rs.json"
compare "XML override policy SHA-256" "$work/xml-override-policy-cs.sha" "$work/xml-override-policy-rs.sha"

echo "== XML override resource parsing and canonicalization =="
cs_harness xml-override-reader "$work/xml-override-reader-cs.json" > "$work/xml-override-reader-cs.sha"
rs_harness xml-override-reader "$work/xml-override-reader-rs.json" > "$work/xml-override-reader-rs.sha"
compare "XML override reader JSON" "$work/xml-override-reader-cs.json" "$work/xml-override-reader-rs.json"
compare "XML override reader SHA-256" "$work/xml-override-reader-cs.sha" "$work/xml-override-reader-rs.sha"

echo "== XML per-mod declaration aggregation =="
cs_harness xml-override-aggregation "$work/xml-override-aggregation-cs.json" > "$work/xml-override-aggregation-cs.sha"
rs_harness xml-override-aggregation "$work/xml-override-aggregation-rs.json" > "$work/xml-override-aggregation-rs.sha"
compare "XML override aggregation JSON" "$work/xml-override-aggregation-cs.json" "$work/xml-override-aggregation-rs.json"
compare "XML override aggregation SHA-256" "$work/xml-override-aggregation-cs.sha" "$work/xml-override-aggregation-rs.sha"

echo "== XML override tooltip generation =="
cs_harness xml-override-tooltips "$work/xml-override-tooltips-cs.json" > "$work/xml-override-tooltips-cs.sha"
rs_harness xml-override-tooltips "$work/xml-override-tooltips-rs.json" > "$work/xml-override-tooltips-rs.sha"
compare "XML override tooltip JSON" "$work/xml-override-tooltips-cs.json" "$work/xml-override-tooltips-rs.json"
compare "XML override tooltip SHA-256" "$work/xml-override-tooltips-cs.sha" "$work/xml-override-tooltips-rs.sha"

echo "== XML cross-mod conflict analysis =="
cs_harness xml-override-analysis "$work/xml-override-analysis-cs.json" > "$work/xml-override-analysis-cs.sha"
rs_harness xml-override-analysis "$work/xml-override-analysis-rs.json" > "$work/xml-override-analysis-rs.sha"
compare "XML override conflict-analysis JSON" "$work/xml-override-analysis-cs.json" "$work/xml-override-analysis-rs.json"
compare "XML override conflict-analysis SHA-256" "$work/xml-override-analysis-cs.sha" "$work/xml-override-analysis-rs.sha"

echo "== ModFile category and path resolution =="
mod_resolution_root="$work/mod-file-resolution"
cs_harness mod-file-resolution "$mod_resolution_root" "$work/mod-file-resolution-cs.json" > "$work/mod-file-resolution-cs.sha"
rs_harness mod-file-resolution "$mod_resolution_root" "$work/mod-file-resolution-rs.json" > "$work/mod-file-resolution-rs.sha"
compare "ModFile category and path resolution JSON" "$work/mod-file-resolution-cs.json" "$work/mod-file-resolution-rs.json"
compare "ModFile category and path resolution SHA-256" "$work/mod-file-resolution-cs.sha" "$work/mod-file-resolution-rs.sha"

echo "== Compiled enum addition conflicts =="
cs_harness enum-conflicts "$work/enum-conflicts-cs.json" > "$work/enum-conflicts-cs.sha"
rs_harness enum-conflicts "$work/enum-conflicts-rs.json" > "$work/enum-conflicts-rs.sha"
compare "enum conflict analysis JSON" "$work/enum-conflicts-cs.json" "$work/enum-conflicts-rs.json"
compare "enum conflict analysis SHA-256" "$work/enum-conflicts-cs.sha" "$work/enum-conflicts-rs.sha"

echo "== ModFile load-order-aware conflict aggregation =="
cs_harness mod-file-conflicts "$work/mod-file-conflicts-cs.json" > "$work/mod-file-conflicts-cs.sha"
rs_harness mod-file-conflicts "$work/mod-file-conflicts-rs.json" > "$work/mod-file-conflicts-rs.sha"
compare "ModFile conflict aggregation JSON" "$work/mod-file-conflicts-cs.json" "$work/mod-file-conflicts-rs.json"
compare "ModFile conflict aggregation SHA-256" "$work/mod-file-conflicts-cs.sha" "$work/mod-file-conflicts-rs.sha"

echo "== Precompiled body and wrapper conflict analysis =="
cs_harness precompiled-conflicts "$work/precompiled-conflicts-cs.json" > "$work/precompiled-conflicts-cs.sha"
rs_harness precompiled-conflicts "$work/precompiled-conflicts-rs.json" > "$work/precompiled-conflicts-rs.sha"
compare "precompiled conflict analysis JSON" "$work/precompiled-conflicts-cs.json" "$work/precompiled-conflicts-rs.json"
compare "precompiled conflict analysis SHA-256" "$work/precompiled-conflicts-cs.sha" "$work/precompiled-conflicts-rs.sha"

echo "== Loose script input selection =="
selection_root="$work/script-selection"
mkdir -p \
    "$selection_root/modA/content/scripts/nested" \
    "$selection_root/modA/content/other" \
    "$selection_root/modB/content/scripts" \
    "$selection_root/modC/content/scripts" \
    "$selection_root/modD/Content/Scripts" \
    "$selection_root/modD/content" \
    "$selection_root/modE/content/inner/content/scripts" \
    "$selection_root/modE/content/inner/content" \
    "$selection_root/modF/content/scripts" \
    "$selection_root/modF/content/nested" \
    "$selection_root/modG/content/scripts" \
    "$selection_root/modH/scripts"
printf x > "$selection_root/modA/content/scripts/a.ws"
printf x > "$selection_root/modA/content/scripts/nested/b.WS"
printf x > "$selection_root/modA/content/other/c.ws"
printf x > "$selection_root/modA/content/precompiled.rsblob"
printf x > "$selection_root/modB/content/scripts/d.ws"
printf x > "$selection_root/modB/content/precompiled.RSBLOB"
printf x > "$selection_root/modC/content/scripts/e.ws"
printf x > "$selection_root/modC/content/scripts/precompiled.rsblob"
printf x > "$selection_root/modD/Content/Scripts/f.Ws"
printf x > "$selection_root/modD/content/Precompiled.RsBlob"
printf x > "$selection_root/modE/content/inner/content/scripts/g.ws"
printf x > "$selection_root/modE/content/inner/content/precompiled.rsblob"
printf x > "$selection_root/modF/content/scripts/h.ws"
printf x > "$selection_root/modF/content/nested/precompiled.rsblob"
printf x > "$selection_root/modG/content/scripts/i.ws"
printf x > "$selection_root/modG/content/other.rsblob"
printf x > "$selection_root/modH/scripts/j.ws"
find "$selection_root" -type f -print | LC_ALL=C sort > "$work/script-selection-paths.txt"
cs_harness script-source-selection "$work/script-selection-paths.txt" "$work/script-selection-cs.json" > "$work/script-selection-cs.sha"
rs_harness script-source-selection "$work/script-selection-paths.txt" "$work/script-selection-rs.json" > "$work/script-selection-rs.sha"
compare "loose script input selection JSON" "$work/script-selection-cs.json" "$work/script-selection-rs.json"
compare "loose script input selection SHA-256" "$work/script-selection-cs.sha" "$work/script-selection-rs.sha"

echo "== Vanilla baseline fingerprint =="
base="$work/base"
mkdir -p "$base/nested"
printf 'class A {}\n' > "$base/A.ws"
printf 'class B {}\n' > "$base/nested/B-é.ws"
printf 'class C {}\n' > "$base/C+&.ws"
cs_harness baseline-entries "$base" > "$work/base-cs.txt"
rs_harness baseline-entries "$base" > "$work/base-rs.txt"
compare "baseline fingerprint" "$work/base-cs.txt" "$work/base-rs.txt"

echo "== Loose WitcherScript symbol/member reader =="
cp "$root/scripts/diff-csharp-harness/fixtures/symbols.ws" "$work/symbols.ws"
cs_harness witcher-symbols "$work/symbols.ws" "$work/cs-witcher-index.json" > "$work/cs-witcher-index.sha"
rs_harness witcher-symbols "$work/symbols.ws" "$work/rs-witcher-index.json" > "$work/rs-witcher-index.sha"
compare "WitcherScript symbol/member JSON" "$work/cs-witcher-index.json" "$work/rs-witcher-index.json"
compare "WitcherScript symbol/member SHA-256" "$work/cs-witcher-index.sha" "$work/rs-witcher-index.sha"

echo "== Compiled-script symbol/dependency reader =="
python3 "$root/scripts/diff-csharp-harness/make-symbol-fixture.py" "$work/symbols.rsblob"
cs_harness rsblob-symbols "$work/symbols.rsblob" "$work/cs-symbol-index.json" > "$work/cs-symbol-index.sha"
rs_harness rsblob-symbols "$work/symbols.rsblob" "$work/rs-symbol-index.json" > "$work/rs-symbol-index.sha"
compare "rsblob symbol/dependency JSON" "$work/cs-symbol-index.json" "$work/rs-symbol-index.json"
compare "rsblob symbol/dependency SHA-256" "$work/cs-symbol-index.sha" "$work/rs-symbol-index.sha"

echo "== Compiled-script symbol-cache interoperability =="
printf 'same source bytes\n' > "$work/symbol-source.rsblob"
mkdir -p "$work/cache-csharp-to-rust" "$work/cache-rust-to-csharp"
cs_harness symbol-cache "$work/symbol-source.rsblob" "$work/cache-csharp-to-rust" "$work/cs-cache-entry.json" > "$work/cs-cache-result.txt"
rs_harness symbol-cache "$work/symbol-source.rsblob" "$work/cache-csharp-to-rust" "$work/rs-cache-after-cs.json" > "$work/rs-cache-result.txt"
compare "symbol-cache/C# entry read by Rust" "$work/cs-cache-entry.json" "$work/rs-cache-after-cs.json"
grep -Fxq "false" "$work/cs-cache-result.txt" && grep -Fxq "true" "$work/rs-cache-result.txt" || { echo "FAIL  symbol-cache/C# to Rust cache-hit behavior"; fail=1; }
sed -n '2p' "$work/cs-cache-result.txt" > "$work/cs-cache-hash.txt"
sed -n '2p' "$work/rs-cache-result.txt" > "$work/rs-cache-hash.txt"
compare "symbol-cache/C# to Rust source identity" "$work/cs-cache-hash.txt" "$work/rs-cache-hash.txt"
rs_harness symbol-cache "$work/symbol-source.rsblob" "$work/cache-rust-to-csharp" "$work/rs-cache-entry.json" > "$work/rs-cache-first-result.txt"
cs_harness symbol-cache "$work/symbol-source.rsblob" "$work/cache-rust-to-csharp" "$work/cs-cache-after-rs.json" > "$work/cs-cache-after-rs-result.txt"
compare "symbol-cache/Rust entry read by C#" "$work/rs-cache-entry.json" "$work/cs-cache-after-rs.json"
grep -Fxq "false" "$work/rs-cache-first-result.txt" && grep -Fxq "true" "$work/cs-cache-after-rs-result.txt" || { echo "FAIL  symbol-cache/Rust to C# cache-hit behavior"; fail=1; }
sed -n '2p' "$work/rs-cache-first-result.txt" > "$work/rs-cache-first-hash.txt"
sed -n '2p' "$work/cs-cache-after-rs-result.txt" > "$work/cs-cache-after-rs-hash.txt"
compare "symbol-cache/Rust to C# source identity" "$work/rs-cache-first-hash.txt" "$work/cs-cache-after-rs-hash.txt"

echo "== POTATO70 bundle indexing and resource extraction =="
bundle_fixtures="$work/remastered-bundles"
python3 "$root/scripts/diff-csharp-harness/make-bundle-fixture.py" "$bundle_fixtures"
cs_harness remastered-bundle \
    "$bundle_fixtures/potato304.bundle" \
    "$bundle_fixtures/potato320.bundle" \
    "$work/cs-bundle-extract" \
    "$work/cs-bundle.json" > "$work/cs-bundle.sha"
rs_harness remastered-bundle \
    "$bundle_fixtures/potato304.bundle" \
    "$bundle_fixtures/potato320.bundle" \
    "$work/rs-bundle-extract" \
    "$work/rs-bundle.json" > "$work/rs-bundle.sha"
compare "POTATO70 index/resource JSON" "$work/cs-bundle.json" "$work/rs-bundle.json"
compare "POTATO70 index/resource SHA-256" "$work/cs-bundle.sha" "$work/rs-bundle.sha"

echo "== Bundle listing-cache interoperability =="
for bundle_name in potato304 legacy; do
    bundle_path="$bundle_fixtures/$bundle_name.bundle"
    cs_to_rs_cache="$work/bundle-cache-$bundle_name-cs-to-rs"
    rs_to_cs_cache="$work/bundle-cache-$bundle_name-rs-to-cs"
    mkdir -p "$cs_to_rs_cache" "$rs_to_cs_cache"

    cs_harness bundle-listing-cache "$bundle_path" "$cs_to_rs_cache" "$work/cs-$bundle_name-cache-entry.json" > "$work/cs-$bundle_name-cache-result.txt"
    rs_harness bundle-listing-cache "$bundle_path" "$cs_to_rs_cache" "$work/rs-$bundle_name-after-cs-cache-entry.json" > "$work/rs-$bundle_name-after-cs-cache-result.txt"
    compare "bundle-cache/$bundle_name C# entry read by Rust" "$work/cs-$bundle_name-cache-entry.json" "$work/rs-$bundle_name-after-cs-cache-entry.json"
    grep -Fxq "false" "$work/cs-$bundle_name-cache-result.txt" && grep -Fxq "true" "$work/rs-$bundle_name-after-cs-cache-result.txt" || { echo "FAIL  bundle-cache/$bundle_name C# to Rust cache-hit behavior"; fail=1; }
    sed -n '3p' "$work/cs-$bundle_name-cache-result.txt" > "$work/cs-$bundle_name-cache-hash.txt"
    sed -n '3p' "$work/rs-$bundle_name-after-cs-cache-result.txt" > "$work/rs-$bundle_name-after-cs-cache-hash.txt"
    compare "bundle-cache/$bundle_name C# to Rust identity" "$work/cs-$bundle_name-cache-hash.txt" "$work/rs-$bundle_name-after-cs-cache-hash.txt"

    rs_harness bundle-listing-cache "$bundle_path" "$rs_to_cs_cache" "$work/rs-$bundle_name-cache-entry.json" > "$work/rs-$bundle_name-cache-result.txt"
    cs_harness bundle-listing-cache "$bundle_path" "$rs_to_cs_cache" "$work/cs-$bundle_name-after-rs-cache-entry.json" > "$work/cs-$bundle_name-after-rs-cache-result.txt"
    compare "bundle-cache/$bundle_name Rust entry read by C#" "$work/rs-$bundle_name-cache-entry.json" "$work/cs-$bundle_name-after-rs-cache-entry.json"
    grep -Fxq "false" "$work/rs-$bundle_name-cache-result.txt" && grep -Fxq "true" "$work/cs-$bundle_name-after-rs-cache-result.txt" || { echo "FAIL  bundle-cache/$bundle_name Rust to C# cache-hit behavior"; fail=1; }
    sed -n '3p' "$work/rs-$bundle_name-cache-result.txt" > "$work/rs-$bundle_name-cache-hash.txt"
    sed -n '3p' "$work/cs-$bundle_name-after-rs-cache-result.txt" > "$work/cs-$bundle_name-after-rs-cache-hash.txt"
    compare "bundle-cache/$bundle_name Rust to C# identity" "$work/rs-$bundle_name-cache-hash.txt" "$work/cs-$bundle_name-after-rs-cache-hash.txt"
done

if [ "$fail" -ne 0 ]; then
	echo "Differential validation FAILED."
	exit 1
fi
echo "Differential validation passed."
