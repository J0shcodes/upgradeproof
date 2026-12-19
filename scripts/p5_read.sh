#!/usr/bin/env bash
# P5: PUBLIC READ-ONLY checks of the X5 testnet vault. No signing, no submission:
# every invoke uses --send=no with a PUBLIC key as source; `contract fetch` reads the code.
# Every value is required: if a read fails, is empty or has the wrong form, the script
# exits non-zero and writes no output file. Zero is a valid value.
# usage: scripts/p5_read.sh <new-out-file>
set -euo pipefail
cd "$(dirname "$0")/.."
export STELLAR_NO_UPDATE_CHECK=1
source evidence/x5/manifest.env
OUT=${1:?usage: scripts/p5_read.sh <new-out-file>}
[ ! -e "$OUT" ] || { echo "error: $OUT exists; refusing to overwrite evidence" >&2; exit 2; }
TMP=$(mktemp -d); trap 'rm -rf "$TMP"' EXIT
RPC=https://soroban-testnet.stellar.org/
NUMBER='^(0|-?[1-9][0-9]*)$'; HASH='^[0-9a-f]{64}$'; ACCOUNT='^[GC][A-Z2-7]{55}$'

# record <name> <pattern> <command...>: run one read, check it, then keep it.
record() {
  local name=$1 pattern=$2 value; shift 2
  if ! value=$("$@" 2>"$TMP/err"); then
    echo "error: reading $name failed: $(tail -n 1 "$TMP/err")" >&2; exit 1
  fi
  value=${value//\"/}
  if ! [[ $value =~ $pattern ]]; then
    echo "error: reading $name gave an empty or unexpected value: '$value'" >&2; exit 1
  fi
  echo "$name=$value" >> "$TMP/out"
}
view() { stellar contract invoke --network testnet --send=no --source-account "$ADMIN" --id "$1" -- "${@:2}"; }
latest_ledger() {
  curl -sSf -m 30 "$RPC" -H 'content-type: application/json' \
    -d '{"jsonrpc":"2.0","id":1,"method":"getLatestLedger"}' \
    | python3 -I -c 'import json,sys;print(json.load(sys.stdin)["result"]["sequence"])'
}
live_code() {
  stellar contract fetch --network testnet --id "$VAULT" -o "$TMP/live.wasm" || return 1
  [ -s "$TMP/live.wasm" ] || return 1
  sha256sum "$TMP/live.wasm" | cut -d' ' -f1
}

echo "read_at_utc=$(date -u +%FT%TZ)" > "$TMP/out"
record latest_ledger "$NUMBER" latest_ledger
echo "vault=$VAULT" >> "$TMP/out"
record live_code_sha256 "$HASH" live_code
record vault.version "$NUMBER" view "$VAULT" version
record vault.admin "$ACCOUNT" view "$VAULT" admin
record vault.alice "$NUMBER" view "$VAULT" balance --who "$ALICE"
record vault.bob "$NUMBER" view "$VAULT" balance --who "$BOB"
record vault.liabilities "$NUMBER" view "$VAULT" liabilities
record token.vault "$NUMBER" view "$TOKEN" balance --id "$VAULT"
record token.alice "$NUMBER" view "$TOKEN" balance --id "$ALICE"
record token.bob "$NUMBER" view "$TOKEN" balance --id "$BOB"
mv "$TMP/out" "$OUT"
cat "$OUT"
