#!/usr/bin/env bash
set -euo pipefail

root=$(git rev-parse --show-toplevel)
fixture=$(cd "$(dirname "$0")" && pwd)
scratch=${1:?usage: prove-merges.sh SCRATCH_PARENT}
mkdir -p "$scratch"
scratch=$(cd "$scratch" && pwd)
scratch=$(mktemp -d "$scratch/merge-proof.XXXXXX")
repo="$scratch/branches"
mkdir "$repo"
git -C "$repo" init -q
git -C "$repo" config user.name fixture
git -C "$repo" config user.email fixture@example.invalid
mkdir -p "$repo/src/sections" "$repo/tests" "$repo/src/production"
cp "$fixture/base.rs" "$repo/src/base.rs"
cp "$fixture/harness.rs" "$repo/harness.rs"
cp "$fixture/alpha.rs" "$repo/src/sections/alpha.rs"
cp "$fixture/beta.rs" "$repo/src/sections/beta.rs"
git -C "$repo" add src/base.rs harness.rs
git -C "$repo" commit -qm base
git -C "$repo" branch base
base=$(git -C "$repo" rev-parse HEAD)

git -C "$repo" checkout -qb alpha-topic
cp "$fixture/alpha_test.rs" "$repo/tests/alpha.rs"
git -C "$repo" add src/sections/alpha.rs tests/alpha.rs
git -C "$repo" commit -qm alpha

git -C "$repo" checkout -q "$base"
git -C "$repo" checkout -qb beta-topic
mkdir -p "$repo/tests"
cp "$fixture/beta_test.rs" "$repo/tests/beta.rs"
git -C "$repo" add src/sections/beta.rs tests/beta.rs
git -C "$repo" commit -qm beta

for topic in alpha-topic beta-topic; do
    case "$topic" in
        alpha-topic) expected=$(printf '%s\n' src/sections/alpha.rs tests/alpha.rs | sort) ;;
        beta-topic) expected=$(printf '%s\n' src/sections/beta.rs tests/beta.rs | sort) ;;
    esac
    actual=$(git -C "$repo" diff --name-only "$base...$topic" | sort)
    test "$actual" = "$expected"
done

run_order() {
    local order=$1 first=$2 second=$3 tree temp
    tree=$(git -C "$repo" merge-tree --write-tree --merge-base="$base" "$first" "$second")
    expected=$(printf '%s
' src/sections/alpha.rs src/sections/beta.rs tests/alpha.rs tests/beta.rs | sort)
    actual=$(git -C "$repo" diff --name-only "$base" "$tree" | sort)
    test "$actual" = "$expected"
    for shared in src/base.rs harness.rs; do
        test "$(git -C "$repo" rev-parse "$base:$shared")" = "$(git -C "$repo" rev-parse "$tree:$shared")"
    done
    temp=$(mktemp -d "$scratch/$order.XXXXXX")
    git -C "$repo" archive "$tree" | tar -x -C "$temp"
    mkdir -p "$temp/production"
    cp "$root/crates/world-simulation/src/graphics/snapshot_wire/codec.rs" "$temp/production/codec.rs"
    cp "$root/crates/world-simulation/src/graphics/snapshot_wire/frame.rs" "$temp/production/frame.rs"
    rustc --edition=2024 --test "$temp/harness.rs" -o "$temp/proof"
    "$temp/proof" --nocapture > "$scratch/$order.log" 2>&1
    printf 'merge-tree=%s\nrustc test exit=0\n' "$tree" >> "$scratch/$order.log"
    printf '%s\n' "$tree" >> "$scratch/trees.txt"
    rm -rf "$temp"
}
: > "$scratch/trees.txt"
run_order alpha-beta alpha-topic beta-topic
run_order beta-alpha beta-topic alpha-topic
test "$(sed -n '1p' "$scratch/trees.txt")" = "$(sed -n '2p' "$scratch/trees.txt")"

temp=$(mktemp -d "$scratch/collision.XXXXXX")
git -C "$repo" archive "$(sed -n '1p' "$scratch/trees.txt")" | tar -x -C "$temp"
sed -i 's/\*b"BETA"/*b"ALPH"/' "$temp/src/sections/beta.rs"
mkdir -p "$temp/production"
cp "$root/crates/world-simulation/src/graphics/snapshot_wire/codec.rs" "$temp/production/codec.rs"
cp "$root/crates/world-simulation/src/graphics/snapshot_wire/frame.rs" "$temp/production/frame.rs"
rustc --edition=2024 --test "$temp/harness.rs" -o "$temp/proof"
"$temp/proof" --exact merge_proof::production_frame_rejects_duplicate_feature_tag --nocapture > "$scratch/collision.log" 2>&1
grep -q 'production_frame_rejects_duplicate_feature_tag' "$scratch/collision.log"
echo 'same-tag collision rejected by production Frame duplicate-tag check' >> "$scratch/collision.log"
rm -rf "$temp"
cat "$scratch/alpha-beta.log" "$scratch/beta-alpha.log" "$scratch/collision.log" > "$scratch/c3-green.log"
printf 'C3 merge proof passed; logs: %s\n' "$scratch"
