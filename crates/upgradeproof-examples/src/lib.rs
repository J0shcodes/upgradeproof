//! Example scenario adapters for the UpgradeProof rehearsal engine.
//! One module per contract. Copy one as the starting point for your own
//! (see docs/ADAPTER_GUIDE.md).
pub mod upgrade_checks;
pub mod vault;
pub mod vesting;
pub mod vesting_checkpoint;

use harness::{CallRecord, Expect, Invariant, Probes, ScenarioAdapter};
use soroban_sdk::{Address, BytesN, Env};
use std::collections::BTreeMap;

/// Wraps any adapter and removes its scenario steps. A rehearsal that
/// replays nothing must never pass; this exists to show that, from the CLI.
pub struct NoSteps<A>(pub A);

impl<A: ScenarioAdapter> ScenarioAdapter for NoSteps<A> {
    type Fixture = A::Fixture;
    type Step = A::Step;

    fn environment(&self) -> Env {
        self.0.environment()
    }
    fn seed(&self, env: &Env) -> A::Fixture {
        self.0.seed(env)
    }
    fn target(&self, f: &A::Fixture) -> Address {
        self.0.target(f)
    }
    fn upgrade(&self, env: &Env, f: &A::Fixture, wasm: &BytesN<32>) -> CallRecord {
        self.0.upgrade(env, f, wasm)
    }
    fn scenario(&self) -> Vec<A::Step> {
        vec![]
    }
    fn run_step(&self, env: &Env, f: &A::Fixture, step: &A::Step) -> CallRecord {
        self.0.run_step(env, f, step)
    }
    fn observe(&self, env: &Env, f: &A::Fixture) -> Probes {
        self.0.observe(env, f)
    }
    fn invariants(
        &self,
        env: &Env,
        f: &A::Fixture,
        pre: Option<&BTreeMap<String, String>>,
    ) -> Vec<(&'static str, Invariant)> {
        self.0.invariants(env, f, pre)
    }
    fn expect(&self, step: &A::Step) -> Option<Expect> {
        self.0.expect(step)
    }
    fn migrate(&self, env: &Env, f: &A::Fixture) -> Option<CallRecord> {
        self.0.migrate(env, f)
    }
}
