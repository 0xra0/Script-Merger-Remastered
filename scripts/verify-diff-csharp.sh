#!/usr/bin/env bash
# Differential validation of the Rust port against the C# reference.
#
# Compares, byte-for-byte or line-for-line:
#   1. compiler compile/check results and .rsblob output for fixed corpora
#   2. MergeInventory XML serialization (XmlSerializer-shaped output)
#   3. unregistered merge-output discovery
#   4. vanilla-baseline fingerprinting (System.Text.Json entry bytes)
#
# Requirements: dotnet SDK (8+), cargo. Run from the repository root or anywhere.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

echo "== Building C# reference =="
dotnet build src/WSCompiler.Cli/WSCompiler.Cli.csproj -c Release -v q -nologo >/dev/null
dotnet build src/WitcherScriptMerger.Engine/WitcherScriptMerger.Engine.csproj -c Release -v q -nologo >/dev/null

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

echo "== Vanilla baseline fingerprint =="
base="$work/base"
mkdir -p "$base/nested"
printf 'class A {}\n' > "$base/A.ws"
printf 'class B {}\n' > "$base/nested/B-é.ws"
printf 'class C {}\n' > "$base/C+&.ws"
cs_harness baseline-entries "$base" > "$work/base-cs.txt"
rs_harness baseline-entries "$base" > "$work/base-rs.txt"
compare "baseline fingerprint" "$work/base-cs.txt" "$work/base-rs.txt"

if [ "$fail" -ne 0 ]; then
	echo "Differential validation FAILED."
	exit 1
fi
echo "Differential validation passed."
