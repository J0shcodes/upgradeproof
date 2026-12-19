#!/usr/bin/env bash
# Build every contract fixture to WASM (target/wasm32v1-none/release/*.wasm).
set -euo pipefail
cd "$(dirname "$0")/.."
for p in vault-v1 vault-v2-compat vault-v2a-state vault-v2b-auth vault-v2c-event vault-v2c-extra vault-caller \
         vault-v2m-ok vault-v2m-fail vault-v2-cosign vault-v2-signer vesting-v1 vesting-v2-compat vesting-v2-units \
         vesting-v2-compatible vesting-v2-defective \
         vault-v2-open-upgrade vault-v2-no-upgrade vesting-v2-open-upgrade; do
  stellar contract build --package "$p" --locked
done
sha256sum target/wasm32v1-none/release/vault_*.wasm target/wasm32v1-none/release/vesting_*.wasm
