# UpgradeProof report

**PASS** (exit code 0)

| | |
|---|---|
| Scenario | `vault`: Token vault with two depositors; deposit, withdraw and an overdraw that must fail |
| Candidate | `compatible`: Only version() changes |
| Baseline WASM | `vault_v1.wasm` sha256 `834cb3e1804a435b3f8f5015811786a67e048d642fe0bc1ab76f38dfae51c26a` |
| Candidate WASM | `vault_v2_compat.wasm` sha256 `6f1a48b49e1c395ac2a598bf6190f797112435bb43d5e294e94dbb1562240477` |
| Tool | upgradeproof 0.1.0 (soroban-sdk 30.0.0), report schema 1 |

## Why

- no unexpected findings; required invariants held; no required evidence missing

## Coverage

| Checkpoint | Probes | Invariants held | Violated | Unavailable | Not applicable |
|---|---:|---:|---:|---:|---:|
| before upgrade | 9 | 2 | 0 | 0 | 1 |
| after upgrade | 9 | 3 | 0 | 0 | 0 |
| AliceDeposits(50) | 9 | 2 | 0 | 0 | 1 |
| BobWithdraws(80) | 9 | 2 | 0 | 0 | 1 |
| BobOverdraws(10000) | 9 | 2 | 0 | 0 | 1 |

## Declared intended changes

- after upgrade `Observable` `vault.version`: the new version reports 2 (matched)
- AliceDeposits(50) `Observable` `vault.version`: the new version reports 2 (matched)
- BobWithdraws(80) `Observable` `vault.version`: the new version reports 2 (matched)
- BobOverdraws(10000) `Observable` `vault.version`: the new version reports 2 (matched)

## Findings that block (0)

None.

## Expected changes shown (4)

- after upgrade `Observable` vault.version: the new version reports 2
- AliceDeposits(50) `Observable` vault.version: the new version reports 2
- BobWithdraws(80) `Observable` vault.version: the new version reports 2
- BobOverdraws(10000) `Observable` vault.version: the new version reports 2

## Counts

Unexpected 0, incomplete 0, expected 4, metadata 20 (explained by the upgrade itself or the test tool; listed in `report.json`).

## What this result means

A pass means: for the declared scenario steps, from this pre-state, no unexpected differences were observed and the required invariants held. It is not a security audit or proof of upgrade safety. Authorization is recorded under host simulation; cryptographic signatures are not verified. Only the steps, probes and invariants the adapter defines are covered.
