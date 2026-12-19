# The `upgradeproof` command line

`upgradeproof` rehearses an in-place Soroban upgrade on existing state and exits with a code a script or CI job can act on. It runs the **compiled example scenarios**, not arbitrary WASM files: each scenario is a Rust adapter written for one contract (see [ADAPTER_GUIDE.md](ADAPTER_GUIDE.md)).

## Run it
```
./scripts/build_fixtures.sh                       # build the contract fixtures to WASM (needs the Stellar CLI)
cargo run -p upgradeproof-cli -- list             # scenarios and candidates
cargo run -p upgradeproof-cli -- check --scenario vault --candidate state-bug --out-dir out/state-bug
echo $?                                           # 1
```
Use a normal (debug) build. A `--release` build aborts on panic, so errors inside a rehearsal could not be turned into exit code 2; the program refuses to run in that case.

## Commands and options
```
upgradeproof list
upgradeproof check --scenario <id> --candidate <id> [--out-dir <dir>] [--wasm-dir <dir>] [--no-intended-changes]
upgradeproof --help
```
| Option | Meaning |
|---|---|
| `--scenario`, `--candidate` | Names from `list` |
| `--out-dir` | Writes `report.json`, `report.md`, `raw.txt`, `metadata.json`. Without it the Markdown report goes to stdout. An earlier report in that directory is first moved, unchanged, to `superseded-<n>/`, so a failed rehearsal does not leave an old result looking current. This does not cover a run that stops before it starts: a mistyped command or option (including `--out-dir=DIR` with an `=`, which is not accepted) or a read-only directory exits 2 and leaves the old files in place, so check the exit code, not the files. Files are written under temporary names and renamed only when all four are complete |
| `--wasm-dir` | Where the built `.wasm` files are. Default `target/wasm32v1-none/release` |
| `--no-intended-changes` | Ignore the changes the candidate declares as intended, to see what would block |

## Exit codes
| Code | Meaning |
|---|---|
| 0 | No unexpected differences, required invariants held, required evidence present |
| 1 | A regression was observed. If required evidence is also missing, the report says "required evidence also incomplete" and `incomplete_evidence` is `true`; the code stays 1 |
| 2 | Invalid input (unknown scenario or candidate, missing or unreadable WASM, bad flag), output directory not writable, the rehearsal could not be completed, **or** required evidence is missing with no regression observed |

A pass never comes from an empty or unreadable run: a scenario with no steps, no probes or no evaluated invariants is incomplete (code 2). The same holds if an invariant disappears, is reported twice, or is evaluated in one branch only, or if the target's installed code cannot be read. If the target does not run the supplied candidate after a reported successful upgrade, the result is 1. Rules can waive none of these.

## The files
| File | Contents | Deterministic? |
|---|---|---|
| `report.json` | Schema version, tool and SDK versions, scenario, baseline and candidate WASM file names and SHA-256, verdict and reasons, coverage, declared intended changes and whether each matched, classified findings, counts, the claims statement | Yes: identical across repeats |
| `report.md` | The same for a reader: blocking findings (values shortened), expected changes, counts | Yes |
| `raw.txt` | Every recording from both branches, unclassified | Yes |
| `metadata.json` | Finish time and duration | **No**, by design |

Reports contain no file-system paths or secrets.

### `report.json` fields
`schema_version` (currently `"1.1"`; 1.1 added `coverage.skipped` and per-checkpoint `candidate_installed`); `tool`; `scenario`; `baseline`, `candidate` (with `wasm_file`, `wasm_sha256`); `verdict` (`outcome` pass/regression/incomplete, `exit_code`, `incomplete_evidence`, `reasons`); `coverage` (`checkpoints` with probe and invariant counts and `candidate_installed`: verified, mismatch, unavailable or not applicable; `scenario_steps`; `skipped`, each a `checkpoint` and the `reason` a comparison was not made or steps were not run); `intended_changes` (`rules` each with `matched`, `rejected`); `findings` (`checkpoint`, `category`, `subject`, `status` unexpected/incomplete/expected/metadata, `reason`, `control`, `candidate`); `finding_counts`; `claims`.

## The GitHub release gate
`.github/workflows/release-gate.yml` runs only when started by hand (Actions > release-gate > Run workflow, `workflow_dispatch`) for one scenario and candidate. Its job fails when the CLI exits 1 or 2. It is **not** wired to pull requests, merges or deployments, so it blocks nothing by itself unless a repository owner makes it a required check. `ci.yml` runs on pushes to `main` and on pull requests; its matrix *expects* the defective candidates to exit 1, so it stays green.

## What a result means
A pass means: for the declared scenario steps, from this pre-state, no unexpected differences were observed and the required invariants held. It is not a security audit or a proof of upgrade safety. Authorisation is recorded under host simulation; cryptographic signatures are not verified. Only the steps, probes and invariants an adapter defines are covered. A rejected step shows that a call failed, not why: the SDK returns the same error for a refused authorisation, a crash and a missing function (see the limits in [ADAPTER_GUIDE.md](ADAPTER_GUIDE.md)). A correct migration that moves data can be blocked by invariants checked before it runs.

## Rules for intended changes
A candidate can declare changes it intends (a version number, an event). Each is matched exactly: same checkpoint, category, subject and values. A rule that matches nothing, matches the wrong number of times, has no reason, or duplicates another **blocks the run**. Rules never excuse a failed upgrade or migration, a failed invariant, missing evidence, or a removed or modified authorisation requirement. A purely added authorisation requirement blocks unless an exact rule matches.

## Known limits of the testnet read script
`scripts/p5_read.sh` (read-only, `--send=no`) rejects empty, malformed or missing values. It still accepts a negative number, removes quotes inside a value, and hashes a fetched file without checking that it is WASM. These are low-severity gaps (P6 verification G2); the script writes nothing to the network.
