#!/usr/bin/env bash
# Regression matrix: run the CLI for every vault, vesting and P6 challenge case and assert the
# exit code. The deliberately bad candidates are EXPECTED to exit 1 here, so this
# job stays green on main. The separate release-gate workflow runs the CLI
# directly, so a bad candidate turns that job red.
#
# Usage: scripts/ci_matrix.sh [out-dir]
# Env:   UP_BIN       path to the CLI (default target/debug/upgradeproof)
#        UP_MATRIX    optional replacement table, one "scenario candidate code" per line
set -uo pipefail
cd "$(dirname "$0")/.."
OUT="${1:-ci-matrix-out}"
BIN="${UP_BIN:-target/debug/upgradeproof}"
[ -x "$BIN" ] || { echo "CLI not built: $BIN" >&2; exit 2; }

TABLE='vault identity 0
vault compatible 0
vault event 0
vault state-bug 1
vault auth-bug 1
vault open-upgrade 1
vault no-upgrade 1
vault event-and-unrelated 1
vault-migration compatible 0
vault-migration migration-fails 1
vesting identity 0
vesting compatible 0
vesting units-bug 1
vesting open-upgrade 1
p6-challenge identity 0
p6-challenge compatible 0
p6-challenge defective 1
vault-empty identity 2'
TABLE="${UP_MATRIX:-$TABLE}"

mkdir -p "$OUT"
pass=0; fail=0
while read -r scenario candidate want; do
  [ -z "$scenario" ] && continue
  mkdir -p "$OUT/$scenario"
  dir="$OUT/$scenario/$candidate"
  "$BIN" check --scenario "$scenario" --candidate "$candidate" --out-dir "$dir" >"$dir.stdout" 2>"$dir.stderr"
  got=$?
  if [ "$got" = "$want" ] && [ -s "$dir/report.json" -o "$want" = 2 ]; then
    echo "PASS  $scenario/$candidate  exit $got"; pass=$((pass+1))
  else
    echo "FAIL  $scenario/$candidate  expected exit $want, got $got"; fail=$((fail+1))
  fi
done <<<"$TABLE"
echo "matrix: $pass passed, $fail failed"
[ "$fail" = 0 ]
