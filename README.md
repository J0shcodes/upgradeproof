# UpgradeProof

UpgradeProof rehearses an **in-place Soroban contract upgrade on existing state** before you ship it, and turns the result into an exit code (0, 1 or 2) that a script or CI job can act on.

It catches the kind of defect a fresh-state test misses: a new version that deploys fine but reads the old stored data wrongly, drops an authorisation requirement, changes an event, or does something else you did not declare.

Built for Stellar Hacks (December 2026). **Testnet only. Not an audit, and not a proof that an upgrade is safe.** See [What this does not claim](#what-this-does-not-claim).

## How it works
1. An **adapter** (Rust, written once per contract) seeds realistic existing state and defines scenario steps, probes and invariants.
2. The engine builds two identical environments, upgrades only one of them in place to the candidate WASM (same address, new code hash), and replays the same steps in both.
3. It compares results, errors, events, recorded authorisation requirements, probes and raw ledger state, and checks the invariants.
4. Declared intended changes (for example `version` 1 to 2) are matched by exact rules. Anything else blocks.

| Exit code | Meaning |
|---|---|
| 0 | No unexpected differences; required invariants held; required evidence present |
| 1 | A regression was observed |
| 2 | Invalid input, or required evidence is missing (never reported as a pass) |

Details: [docs/CLI.md](docs/CLI.md). Writing your own adapter: [docs/ADAPTER_GUIDE.md](docs/ADAPTER_GUIDE.md). Two complete examples (a vault and a vesting contract) are in [crates/upgradeproof-examples](crates/upgradeproof-examples/src).

## Quick start
Needs Linux or macOS with `git`, `curl` and `rustup`. The build was verified on Linux x86_64 (WSL2 and GitHub's `ubuntu-24.04`).

```bash
# 1. Stellar CLI 30.1.0 (soroban-sdk 30 refuses plain cargo builds; see .github/workflows/ci.yml for the pinned checksum)
curl -sSfL -o stellar.tgz https://github.com/stellar/stellar-cli/releases/download/v30.1.0/stellar-cli-30.1.0-x86_64-unknown-linux-gnu.tar.gz
echo "3b63e324c205273d06bced9a629b8b797b39bd160c75badfc261cebf0fcba67b  stellar.tgz" | sha256sum --check --strict
mkdir -p ~/.local/bin && tar xzf stellar.tgz -C ~/.local/bin stellar && rm stellar.tgz   # ~/.local/bin must be on PATH

# 2. Get the code; rustup reads rust-toolchain.toml and installs rustc 1.96.0 and the wasm target on first use
git clone https://github.com/J0shcodes/upgradeproof.git && cd upgradeproof
cargo fetch --locked          # the only step that needs the network (downloads locked crates)

# 3. The demo: builds the WASM fixtures and the CLI, then runs five rehearsals
scripts/demo.sh
```

Expected output (after one line saying it is building; the first run took about 3 minutes on the verification machine; reports go to `demo-out/`):
```
OK         vault/identity           exit 0 (expected 0)  reports: demo-out/vault/identity/report.md
OK         vault/compatible         exit 0 (expected 0)  reports: demo-out/vault/compatible/report.md
OK         vault/state-bug          exit 1 (expected 1)  reports: demo-out/vault/state-bug/report.md
OK         vault/auth-bug           exit 1 (expected 1)  reports: demo-out/vault/auth-bug/report.md
OK         vesting/units-bug        exit 1 (expected 1)  reports: demo-out/vesting/units-bug/report.md
```
The "bad" candidates are **expected** to exit 1; that is the tool working. Read `demo-out/vault/state-bug/report.md` for what it found.

Other commands:
```bash
cargo run -p upgradeproof-cli -- list                       # scenarios and candidates
cargo test --workspace --locked --offline -- --test-threads=1   # 77 tests (includes the saved testnet snapshot)
scripts/ci_matrix.sh                                         # 18-case regression matrix (needs target/debug/upgradeproof)
```
Use the debug build: a `--release` build aborts on panic and the CLI refuses it.

## What is local and what is on testnet
| | Local rehearsal (this repository) | Stellar testnet |
|---|---|---|
| What runs | Soroban host simulation in-process, from a fresh seed or a saved snapshot | Real transactions |
| Authorisation | Recorded as requirements; **no signature is verified** | Real signature checked by the network |
| Defective candidates | Rehearsed here only | **Never deployed**, by rule |
| Network needed | No (after `cargo fetch`) | Yes |

### Testnet evidence (compatible upgrade only)
On 2026-12-18 the compatible vault candidate was uploaded and applied to an existing, seeded testnet vault, signed by the vault's admin. Transactions and reads: [evidence/p5/](evidence/p5/). A later read-only check ([s8_live_before_submission.txt](evidence/p5/s8_live_before_submission.txt), 2026-12-19 23:35 UTC, ledger 6339938) found the vault still on the upgraded code with the same balances.

| Item | Value |
|---|---|
| Network | Stellar testnet (`Test SDF Network ; September 2015`) |
| Vault contract | `CAYAJ2RMJMWKEPPMW7S5EKEN2OW7DRVB3ZMSEM4PHACOVHCCLL7XEIRD` |
| Test token (SAC) | `CDGSNUUUI7WZIXELLYTBJXSJJMLWONBEHDPD7AIFTGQ7X6AN5ALEUT3U` |
| Admin | `GDG7PG56ETCLGRPY2OR647KTCR4ZZKUCVZ253ICBEHZ4DOPNKKSQ2VXG` |
| Upload transaction | `a2e25a1af0447bcbb85547514135a1bc15e2d94473f27cc061eea3faf21bbded` (SUCCESS, ledger 6318757) |
| Upgrade transaction | `344618db0038b222edab8bebf96232809a5e50bad78fa1e6bcb335562f4ad116` (SUCCESS, ledger 6318760) |
| Code hash before / after | `834cb3e1804a435b3f8f5015811786a67e048d642fe0bc1ab76f38dfae51c26a` / `6f1a48b49e1c395ac2a598bf6190f797112435bb43d5e294e94dbb1562240477` |
| Read before and after | `version` 1 to 2; balances (alice 500, bob 200), liabilities 700 and token holdings unchanged |

Explorer: `https://stellar.expert/explorer/testnet/tx/<hash>`. The saved snapshot in `evidence/x5/` is a **historical local copy** of the pre-upgrade state (2026-12-16), not live state. Testnet may be reset, so these IDs may stop resolving.

## CI
- `.github/workflows/ci.yml` builds every fixture, checks the WASM digests in [ci/expected_digests.txt](ci/expected_digests.txt), runs the tests and the matrix. It expects the defective candidates to exit 1, so it stays green.
- `.github/workflows/release-gate.yml` is started by hand for one scenario and candidate. Its job goes **red** when the CLI exits 1 or 2. It is not wired to merges or deployments, so a red run is the gate doing its job, not a broken pipeline.

Runs on commit `22baf96` (the first commit of this repository; the only later change is this table in the README). Each run uploaded its reports as an artefact. The exit code of each red run was 1 (a regression verdict), not 2.

| Run | Result | Meaning |
|---|---|---|
| [`ci` 50552813142](https://github.com/J0shcodes/upgradeproof/actions/runs/50552813142) | success | build with pinned Stellar CLI, WASM digests match `ci/expected_digests.txt` on GitHub's runner, 77 tests, 18-case matrix, artefact upload |
| [`release-gate` vault/compatible 50552837677](https://github.com/J0shcodes/upgradeproof/actions/runs/50552837677) | success | a safe upgrade passes the gate (exit 0) |
| [`release-gate` vault/event 50552830611](https://github.com/J0shcodes/upgradeproof/actions/runs/50552830611) | success | a declared intended change passes (exit 0) |
| [`release-gate` vesting/compatible 50552864830](https://github.com/J0shcodes/upgradeproof/actions/runs/50552864830) | success | second contract, safe upgrade passes (exit 0) |
| [`release-gate` vault/state-bug 50552816812](https://github.com/J0shcodes/upgradeproof/actions/runs/50552816812) | **failure, intended** | state bug blocked (exit 1) |
| [`release-gate` vault/auth-bug 50552823854](https://github.com/J0shcodes/upgradeproof/actions/runs/50552823854) | **failure, intended** | dropped authorisation blocked (exit 1) |
| [`release-gate` vault/open-upgrade 50552844362](https://github.com/J0shcodes/upgradeproof/actions/runs/50552844362) | **failure, intended** | upgrade function open to anyone blocked (exit 1) |
| [`release-gate` vault/no-upgrade 50552851157](https://github.com/J0shcodes/upgradeproof/actions/runs/50552851157) | **failure, intended** | candidate with no working upgrade path blocked (exit 1) |
| [`release-gate` vesting/units-bug 50552857469](https://github.com/J0shcodes/upgradeproof/actions/runs/50552857469) | **failure, intended** | time-units mistake blocked (exit 1) |
| [`release-gate` vesting/open-upgrade 50552871831](https://github.com/J0shcodes/upgradeproof/actions/runs/50552871831) | **failure, intended** | second contract, open upgrade blocked (exit 1) |

Earlier runs in the author's private development repository are not linked here.

## What this does not claim
- It is **not a security audit** and does not prove an upgrade safe. A pass means: for the steps, probes and invariants an adapter defines, no unexpected difference was observed from that pre-state.
- It runs **compiled example scenarios**, not arbitrary WASM files or plug-ins. You add your own adapter and rebuild.
- Authorisation is recorded under host simulation. A rejected step shows a call failed, not why.
- Coverage is limited to two example contracts. No mainnet use. The independent challenge was a separate Claude Code session, not a human audit.
- Known small gaps, all low severity: a mistyped option leaves an earlier report in place (check the exit code); the testnet read script is lenient about some malformed inputs; an invariant the adapter never reports is not noticed by the engine; in a run where baseline and candidate are the same WASM an upgrade that does nothing cannot be detected. See [docs/CLI.md](docs/CLI.md) and [docs/ADAPTER_GUIDE.md](docs/ADAPTER_GUIDE.md).
- Development used Claude Code under the author's supervision, including one separate Claude Code session as an independent challenge. Detailed working notes are kept privately; `evidence/` here holds only the saved testnet snapshot and the testnet upgrade record (see [evidence/README.md](evidence/README.md)).

## Layout
`contracts/` fixture contracts (good and deliberately defective, **never deploy the defective ones**) · `experiments/harness` engine · `crates/upgradeproof-cli` command line · `crates/upgradeproof-examples` adapters · `scripts/` build, demo, CI matrix and testnet read/upgrade scripts · `ci/` expected digests · `docs/` · `evidence/` the saved testnet snapshot (`x5`) and the testnet upgrade record (`p5`).

## Licence
Apache-2.0, Copyright 2026 Joshua Moses. See [LICENSE](LICENSE) and [NOTICE](NOTICE) (third-party software).
