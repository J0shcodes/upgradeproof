# Writing an adapter for your contract

The engine (`experiments/harness`) knows nothing about any contract. Everything specific to yours goes in an **adapter**: a Rust type implementing `ScenarioAdapter`. Two complete, different examples are in [`crates/upgradeproof-examples`](../crates/upgradeproof-examples/src): `vault.rs` (deposit/withdraw) and `vesting.rs` (time-based release). Copy the closer one.

The CLI selects from compiled adapters; it does not load arbitrary plug-ins. To rehearse your contract, add your adapter to the examples crate (or your own crate), register it, and rebuild.

## What the engine does with it
1. Builds **two independent environments** with `seed` and checks they are identical.
2. Upgrades only the candidate, in place, through your contract's own upgrade entrypoint (`upgrade`), then your optional `migrate`. At every later checkpoint it reads the target's code hash from the ledger and requires it to equal the hash of the candidate file. A call that reports success but installs nothing, or installs other code, blocks the run; if the code cannot be read, the run is incomplete. No rule can waive either.
3. Replays the same `scenario` steps in both and compares: results and errors, events, recorded authorisation requirements, your `observe` probes, and the raw ledger.
4. Evaluates your `invariants` and decides the outcome (0 pass, 1 regression, 2 incomplete).

## The methods
| Method | You provide |
|---|---|
| `type Fixture` | The addresses and handles your scenario needs (contract id, token, actors) |
| `type Step` | One scenario action (must implement `Debug`; its text names the checkpoint, so make each step's text unique) |
| `seed(env)` | Deploy the **current** version and create realistic existing state *using the contract's own functions*. Must be deterministic: same call, same result |
| `target(fixture)` | The address of the contract being upgraded |
| `upgrade(env, fixture, wasm_hash)` | Call your upgrade entrypoint with the admin's credentials |
| `scenario()` | The steps to replay |
| `run_step(env, fixture, step)` | Execute one step (use `harness::call` or the `call_as` helper in `vault.rs`) |
| `observe(env, fixture)` | Named probes: values a user would care about (balances, schedules). A read that fails must be an `Err`, never a default |
| `invariants(env, fixture, pre_upgrade)` | Rules that must always hold. Compute the expected value **independently of the contract** where you can (the vesting adapter keeps its own copy of the schedule maths) |
| `expect(step)` *(optional)* | Declare a step's outcome: `Succeeds` or `FailsWith("exact error")`. A step meant to fail should say so; an undeclared failure in both branches leaves the run incomplete |
| `migrate(env, fixture)` *(optional)* | A one-off call the candidate needs after upgrading. If it fails, the run stops and blocks |
| `environment()` *(optional)* | Start from imported ledger state instead of a fresh one |

## Invariants must be reported consistently
Give each invariant a fixed name and report **every** invariant at **every** checkpoint, in both branches. If one does not apply at a checkpoint, report it as `Invariant::NotApplicable` rather than leaving it out. The engine treats each of these as incomplete evidence (exit 2), never as a pass:
- an invariant seen anywhere in the run is missing at a checkpoint, or its name appears twice;
- it applies in one branch and not the other at the same checkpoint;
- it is never evaluated in the candidate after the upgrade.

An invariant that the adapter never reports, or reports as not applicable in **both** branches at every step, is not noticed by the engine; a candidate cannot cause this, but an adapter author can, so review which invariants are actually evaluated in the report's coverage section. In a run where the baseline and the candidate are the same WASM (for example V1 to V1), an upgrade that does nothing cannot be told apart from one that works, because the code hashes are equal.

The shipped adapters apply "balances preserved" only straight after the upgrade (when `pre_upgrade` is given) and report it as not applicable elsewhere; that is a declared phase and is accepted.

## Checklist for a meaningful adapter
- At least one step, and at least one invariant that is actually evaluated after the upgrade and at the end. Otherwise the run is incomplete (exit 2), by design.
- Existing state with **more than one holder**, with values that differ, and at least one **partly used** position (a claim already made, a withdrawal done), so wrong readings of stored data show up.
- At least one step that must **fail**, declared with `expect`.
- Write the expected numbers by hand first, and assert them in a test, so the test does not just copy the contract's output.
- Add a deliberately defective candidate that breaks one thing, and show the run blocks. A tool that has never been seen to block has not been shown to work.
- **Check who may upgrade.** Wrap your adapter in `upgrade_checks::WithUpgradeChecks` (implement `UpgradeAccess`: baseline WASM, admin, a stranger, token). It adds two steps after your scenario: the admin upgrades an *isolated copy* of the branch (must succeed and really install the new code), then a stranger asks the real branch to upgrade (must be rejected, and must change no stored entry of the contract or token). The shipped vault and vesting scenarios use it.
- **Try every admin-only function as a stranger,** and pair each such rejection with the same call made by the right signer.

## Known limits of the checks
- **A rejection's reason is not checked (review F4).** On a refused authorization the SDK returns the generic `Error(Context, InvalidAction)`. A crash, or a function that no longer exists, returns the same text. A step declared `FailsWith("Error(Context, InvalidAction)")` therefore shows that the call failed, **not** that it failed for an authorization reason. Pair it with the same call made by the right signer, as `WithUpgradeChecks` does: if the function is gone or crashes, that positive call fails and the run blocks.
- **A migration that moves data is blocked (review F3).** Invariants are evaluated at "after upgrade", before `migrate` runs. If the candidate's invariants only hold once the migration has moved data, they fail at that checkpoint, and invariant failures can never be waived. Such a candidate is blocked even when the migration is correct. This is deliberate for now: on a live network users can call the contract between the upgrade and the migration, so that window is real. A migration that only adds data, or rewrites it without breaking the invariants in between, can pass.
- **Intended changes are compiled, not configured (review F9).** The CLI supports one generic kind of declared change (a probe whose value changes) plus two contract-specific kinds written in Rust (`registry.rs`). Declaring anything else, such as a new storage key, means writing exact rules in Rust and rebuilding; the P6 challenge needed ten rules for one new key. There is no rule file or rule language.
- **The adapter is trusted.** It is compiled Rust: an adapter that calls the wrong function or reports misleading results can still mislead, within the checks above.

## Registering it with the CLI
In `crates/upgradeproof-cli/src/registry.rs`: add an `Adapter` variant, build it in `run`, and add a `Scenario` entry listing candidate names, their WASM file names and any intended changes. Verdicts are never stored there; they come only from the rehearsal.

## Limits to state honestly
Adapters are authored Rust. Authorisation is observed under host simulation, not by checking signatures. Only the steps, probes and invariants you write are covered. A pass is not an audit.
