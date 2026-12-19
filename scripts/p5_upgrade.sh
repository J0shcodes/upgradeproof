#!/usr/bin/env bash
# P5 TESTNET WRITE. Run ONLY after the founder approved exactly:
#   network testnet; vault $VAULT (evidence/x5/manifest.env); signer alias up_admin;
#   candidate vault_v2_compat.wasm with sha256 APPROVED_HASH below;
#   actions: (1) upload that WASM, (2) invoke `upgrade --new_wasm_hash APPROVED_HASH` on the vault.
# Keys stay in the Stellar CLI keystore; nothing secret is printed. Stops at the first failure, no retries.
set -euo pipefail
cd "$(dirname "$0")/.."
export STELLAR_NO_UPDATE_CHECK=1
APPROVED_HASH=6f1a48b49e1c395ac2a598bf6190f797112435bb43d5e294e94dbb1562240477
APPROVED_VAULT=CAYAJ2RMJMWKEPPMW7S5EKEN2OW7DRVB3ZMSEM4PHACOVHCCLL7XEIRD
APPROVED_ADMIN=GDG7PG56ETCLGRPY2OR647KTCR4ZZKUCVZ253ICBEHZ4DOPNKKSQ2VXG
WASM=target/wasm32v1-none/release/vault_v2_compat.wasm
LOG=evidence/p5/s6_write_log.txt
source evidence/x5/manifest.env
[ -e "$LOG" ] && { echo "refusing: $LOG exists (already run?)"; exit 1; }
fail() { echo "STOP: $*" | tee -a "$LOG"; exit 1; }
: > "$LOG"
echo "started_utc=$(date -u +%FT%TZ)" >> "$LOG"

# Pre-checks: every value must equal the approved one.
[ "$VAULT" = "$APPROVED_VAULT" ] || fail "vault in manifest differs from approved"
[ "$(stellar keys public-key up_admin 2>/dev/null)" = "$APPROVED_ADMIN" ] || fail "up_admin is not the approved admin"
[ "$(sha256sum "$WASM" | cut -d' ' -f1)" = "$APPROVED_HASH" ] || fail "candidate WASM hash differs from approved"
pp=$(curl -sS -m 30 https://soroban-testnet.stellar.org/ -H 'content-type: application/json' -d '{"jsonrpc":"2.0","id":1,"method":"getNetwork"}' | python3 -I -c 'import json,sys;print(json.load(sys.stdin)["result"]["passphrase"])')
[ "$pp" = "Test SDF Network ; September 2015" ] || fail "RPC is not testnet"
T=$(mktemp -d); stellar contract fetch --network testnet --id "$VAULT" -o "$T/live.wasm" 2>/dev/null
[ "$(sha256sum "$T/live.wasm" | cut -d' ' -f1)" = "$WASM_SHA256" ] || fail "live code is not vault_v1 any more"
echo "prechecks=ok" >> "$LOG"

# Action 1: upload.
echo '$ stellar contract upload --network testnet --source-account up_admin --wasm '"$WASM" >> "$LOG"
up=$(stellar contract upload --network testnet --source-account up_admin --wasm "$WASM" 2>"$T/err") || { grep -vE "dotenv|^ *\+|settings\.|^ *$" "$T/err" >> "$LOG"; fail "upload failed"; }
grep -vE "dotenv|^ *\+|settings\.|^ *$" "$T/err" >> "$LOG"; echo "$up" >> "$LOG"
[ "$up" = "$APPROVED_HASH" ] || fail "upload returned hash $up, not the approved hash"

# Action 2: upgrade.
echo '$ stellar contract invoke --network testnet --source-account up_admin --id '"$VAULT"' -- upgrade --new_wasm_hash '"$APPROVED_HASH" >> "$LOG"
stellar contract invoke --network testnet --source-account up_admin --id "$VAULT" -- upgrade --new_wasm_hash "$APPROVED_HASH" >>"$LOG" 2>"$T/err" || { grep -vE "dotenv|^ *\+|settings\.|^ *$" "$T/err" >> "$LOG"; fail "upgrade failed"; }
grep -vE "dotenv|^ *\+|settings\.|^ *$" "$T/err" >> "$LOG"
echo "finished_utc=$(date -u +%FT%TZ)" >> "$LOG"
rm -rf "$T"
cat "$LOG"
