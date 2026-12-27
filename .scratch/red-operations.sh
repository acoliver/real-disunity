#!/usr/bin/env bash
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd)
RESULTS="$ROOT/.scratch/red-operations"
mkdir -p "$RESULTS" "$ROOT/.scratch/tmp"
export RUSTUP_TOOLCHAIN=1.97.0 CARGO_INCREMENTAL=0 TMPDIR="$ROOT/.scratch/tmp"
export DOTNET_ROOT=/home/acoliver/projects/real-disunity/branch-3/.dotnet
export PATH=/home/acoliver/projects/real-disunity/branch-3/.dotnet:$PATH

REPLAY="$ROOT/crates/render-program/src/unity/offscreen/list_replay.rs"
PACK="$ROOT/crates/render-program/src/unity/offscreen/packed_blocks.rs"
BUILD="$ROOT/crates/render-program/src/unity/offscreen/build.rs"
cp "$REPLAY" "$RESULTS/list_replay.rs"
cp "$PACK" "$RESULTS/packed_blocks.rs"
cp "$BUILD" "$RESULTS/build.rs"
restore() {
    cp "$RESULTS/list_replay.rs" "$REPLAY"
    cp "$RESULTS/packed_blocks.rs" "$PACK"
    cp "$RESULTS/build.rs" "$BUILD"
}
trap restore EXIT

run_mutation() {
    local name=$1 package=$2 filter=$3 log="$RESULTS/$1.log" status
    shift 3
    set +e
    (cd "$ROOT" && cargo test --locked -p "$package" "$filter" -- --nocapture) >"$log" 2>&1
    status=$?
    set -e
    restore
    if (( status == 0 )); then
        echo "MISSING_TEST $name"
        return 1
    fi
    if grep -Eq 'error:|could not compile|failed to compile' "$log"; then
        echo "COMPILE_FAILURE $name"
        return 1
    fi
    if ! grep -q 'test .* \.\.\. FAILED' "$log"; then
        echo "NOT_ASSERTION_FAILURE $name"
        return 1
    fi
    echo "EXPECTED_ASSERTION_FAILURE $name"
}

python3 - "$REPLAY" <<'PY'
from pathlib import Path
import sys
p=Path(sys.argv[1]); s=p.read_text()
old='    let mut operation = entry.operation.clone();'
new='''    let mut operation = entry.operation.clone();
    operation.textures = Arc::new((*entry.operation.textures).clone());
    operation.buffers = Arc::new((*entry.operation.buffers).clone());
    if let TypedWork::Draws { pass, draws } = &mut operation.work {
        pass.uses = Arc::new((*pass.uses).clone());
        *draws = Arc::new((**draws).clone());
    }'''
assert s.count(old)==1
p.write_text(s.replace(old,new,1))
PY
run_mutation copied-replay-lists worldrunner-render-program replayed_list_at_another_record_index

python3 - "$PACK" <<'PY'
from pathlib import Path
import sys
p=Path(sys.argv[1]); s=p.read_text()
old='        let neutral = slot.neutral(buffer, min_len)?;'
new='        let neutral = Arc::new(neutral_layout(buffer, &[], min_len)?);'
assert s.count(old)==1
p.write_text(s.replace(old,new,1))
PY
run_mutation rebuilt-layout-every-pack worldrunner-render-program member_keys_are_built_once_and_shared_by_two_packs

python3 - "$BUILD" <<'PY'
from pathlib import Path
import sys
p=Path(sys.argv[1]); s=p.read_text()
old='''        let stale = steps
            .iter()
            .any(|step| matches!(step, steps::Step::Replay(replayed) if replayed.is_stale(&constants_keys)));'''
assert s.count(old)==1
p.write_text(s.replace(old, '        let stale = false;', 1))
PY
run_mutation skipped-shared-stale-check worldrunner-render-program shared_replay_stale_backing_is_refused
