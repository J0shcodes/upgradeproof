#!/usr/bin/env bash
# One-command offline demo. After the tools are installed (see README), this builds the
# contract fixtures to WASM, builds the CLI, then runs five rehearsals and checks each exit code.
# Nothing here touches a network; Cargo needs its dependency cache (`cargo fetch --locked` once).
#
# Usage: scripts/demo.sh [out-dir]      (default out-dir: demo-out)
set -uo pipefail
cd "$(dirname "$0")/.."
OUT="${1:-demo-out}"

LOG="$(mktemp)"; trap 'rm -f "$LOG"' EXIT
echo "demo: building fixtures and CLI (about 3 minutes the first time)..."
scripts/build_fixtures.sh >"$LOG" 2>&1 || { cat "$LOG" >&2; echo "demo: fixture build failed (is the Stellar CLI installed?)" >&2; exit 2; }
cargo build -p upgradeproof-cli --locked --offline >"$LOG" 2>&1 || { cat "$LOG" >&2; echo "demo: CLI build failed (run cargo fetch --locked first?)" >&2; exit 2; }
BIN=target/debug/upgradeproof

bad=0
run() { # scenario candidate expected-exit
  "$BIN" check --scenario "$1" --candidate "$2" --out-dir "$OUT/$1/$2" >/dev/null 2>&1
  got=$?
  if [ "$got" = "$3" ]; then verdict=OK; else verdict="UNEXPECTED"; bad=1; fi
  printf '%-10s %-24s exit %s (expected %s)  %s\n' "$verdict" "$1/$2" "$got" "$3" "reports: $OUT/$1/$2/report.md"
}
run vault   identity   0   # same code: nothing changes
run vault   compatible 0   # only the declared version change
run vault   state-bug  1   # upgrade reads old balances wrongly
run vault   auth-bug   1   # upgrade drops a required authorisation
run vesting units-bug  1   # second contract: time-units mistake
echo
if [ "$bad" = 0 ]; then echo "demo: all five exit codes as expected. Full matrix: scripts/ci_matrix.sh"; else echo "demo: UNEXPECTED exit code" >&2; fi
exit "$bad"
