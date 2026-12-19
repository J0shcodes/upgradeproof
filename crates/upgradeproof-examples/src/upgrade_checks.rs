//! Who may upgrade the contract, asked after the candidate is installed.
//! Wraps any adapter whose contract has an admin-only upgrade function and adds
//! two steps at the end of its scenario. The engine knows nothing about this.
use std::{collections::BTreeMap, fmt};

use crate::{
    vault::{call_as, Vault, VaultAdapter},
    vesting::{Fixture, VestingAdapter},
};
use harness::{CallRecord, Expect, Invariant, Probes, ScenarioAdapter};
use soroban_sdk::{
    testutils::EnvTestConfig,
    xdr::{LedgerEntryData, ScAddress, ScVal},
    Address, BytesN, Env, IntoVal, TryFromVal,
};

/// What the caller receives when authorization fails. The SDK returns the same
/// text for a crash or a missing function, so on its own it does NOT show why a
/// call was rejected. The authorized step before it is what rules those out.
pub const REJECTED: &str = "Error(Context, InvalidAction)";

/// What the checks need to know about a contract.
pub trait UpgradeAccess: ScenarioAdapter {
    /// WASM of the current version.
    fn baseline(&self) -> &[u8];
    fn admin<'a>(&self, f: &'a Self::Fixture) -> &'a Address;
    fn stranger<'a>(&self, f: &'a Self::Fixture) -> &'a Address;
    fn token<'a>(&self, f: &'a Self::Fixture) -> &'a Address;
    /// Ask `contract` to upgrade to `hash`, signed by `signer` only.
    fn upgrade_as(&self, env: &Env, contract: &Address, signer: &Address, hash: &BytesN<32>) -> CallRecord {
        call_as(env, signer, contract, "upgrade", (hash,).into_val(env), &[])
    }
}

impl UpgradeAccess for VaultAdapter {
    fn baseline(&self) -> &[u8] {
        &self.current
    }
    fn admin<'a>(&self, v: &'a Vault) -> &'a Address {
        &v.admin
    }
    fn stranger<'a>(&self, v: &'a Vault) -> &'a Address {
        &v.mallory
    }
    fn token<'a>(&self, v: &'a Vault) -> &'a Address {
        &v.token
    }
}

impl UpgradeAccess for VestingAdapter {
    fn baseline(&self) -> &[u8] {
        &self.current
    }
    fn admin<'a>(&self, f: &'a Fixture) -> &'a Address {
        &f.admin
    }
    fn stranger<'a>(&self, f: &'a Fixture) -> &'a Address {
        &f.mallory
    }
    fn token<'a>(&self, f: &'a Fixture) -> &'a Address {
        &f.token
    }
}

pub struct WithUpgradeChecks<A>(pub A);

pub enum Step<S> {
    Base(S),
    /// Positive control: the admin can still upgrade. Runs in an isolated copy
    /// of the branch, so the branch itself keeps running the candidate.
    AdminUpgradesInACopy,
    /// The same request from someone else, on the branch itself.
    StrangerUpgrades,
}

/// Wrapped steps keep their own names.
impl<S: fmt::Debug> fmt::Debug for Step<S> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Step::Base(s) => s.fmt(f),
            Step::AdminUpgradesInACopy => f.write_str("AdminUpgradesInACopy"),
            Step::StrangerUpgrades => f.write_str("StrangerUpgrades"),
        }
    }
}

/// The WASM both steps try to install: the baseline plus an inert custom
/// section, so it is valid but its hash differs from baseline and candidate.
pub fn probe_wasm(baseline: &[u8]) -> Vec<u8> {
    const NAME: &[u8] = b"upgrade-check";
    let mut wasm = baseline.to_vec();
    wasm.extend([0, NAME.len() as u8 + 1, NAME.len() as u8]);
    wasm.extend(NAME);
    wasm
}

/// The copy forgets which authorizations were already used: the SDK numbers
/// mocked ones from zero in every new environment, so they would collide with
/// those of the original and look like a replay.
fn isolated_copy(env: &Env) -> Env {
    let mut snapshot = env.to_ledger_snapshot();
    snapshot.ledger_entries.retain(|(_, (e, _))| {
        !matches!(&e.data, LedgerEntryData::ContractData(d) if matches!(d.key, ScVal::LedgerKeyNonce(_)))
    });
    let mut copy = Env::from_ledger_snapshot(snapshot);
    copy.set_config(EnvTestConfig { capture_snapshot_at_drop: false });
    copy
}

/// Every stored entry of these contracts, including the code each runs.
fn stored(env: &Env, contracts: &[&Address]) -> BTreeMap<String, String> {
    let wanted: Vec<_> = contracts.iter().map(|a| ScAddress::from(*a)).collect();
    let entries = env.to_ledger_snapshot().ledger_entries.into_iter();
    entries
        .filter(|(_, (e, _))| matches!(&e.data, LedgerEntryData::ContractData(d) if wanted.contains(&d.contract)))
        .map(|(key, (e, live_until))| (format!("{key:?}"), format!("{:?} {live_until:?}", e.data)))
        .collect()
}

impl<A: UpgradeAccess> WithUpgradeChecks<A> {
    fn admin_upgrades(&self, env: &Env, f: &A::Fixture) -> CallRecord {
        let copy = isolated_copy(env);
        let there = |a: &Address| Address::try_from_val(&copy, &ScAddress::from(a)).unwrap();
        let (target, admin) = (there(&self.0.target(f)), there(self.0.admin(f)));
        let hash = copy.deployer().upload_contract_wasm(probe_wasm(self.0.baseline()).as_slice());
        let mut record = self.0.upgrade_as(&copy, &target, &admin, &hash);
        // Success must mean installed, here as everywhere.
        let installed = format!("{:?}", target.executable());
        if record.result.is_ok() && installed != format!("{:?}", Some(soroban_sdk::Executable::Wasm(hash))) {
            record.result = Err("the upgrade reported success but installed nothing".into());
        }
        record
    }

    fn stranger_upgrades(&self, env: &Env, f: &A::Fixture) -> CallRecord {
        let target = self.0.target(f);
        // Uploaded first, so a missing WASM cannot be why the call fails.
        let hash = env.deployer().upload_contract_wasm(probe_wasm(self.0.baseline()).as_slice());
        let watched = [&target, self.0.token(f)];
        let before = stored(env, &watched);
        let mut record = self.0.upgrade_as(env, &target, self.0.stranger(f), &hash);
        if record.result.is_err() && stored(env, &watched) != before {
            record.result = Err("the call was rejected but changed stored state".into());
        }
        record
    }
}

impl<A: UpgradeAccess> ScenarioAdapter for WithUpgradeChecks<A> {
    type Fixture = A::Fixture;
    type Step = Step<A::Step>;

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
    fn migrate(&self, env: &Env, f: &A::Fixture) -> Option<CallRecord> {
        self.0.migrate(env, f)
    }
    fn scenario(&self) -> Vec<Self::Step> {
        let mut steps: Vec<_> = self.0.scenario().into_iter().map(Step::Base).collect();
        steps.extend([Step::AdminUpgradesInACopy, Step::StrangerUpgrades]);
        steps
    }
    fn run_step(&self, env: &Env, f: &A::Fixture, step: &Self::Step) -> CallRecord {
        match step {
            Step::Base(s) => self.0.run_step(env, f, s),
            Step::AdminUpgradesInACopy => self.admin_upgrades(env, f),
            Step::StrangerUpgrades => self.stranger_upgrades(env, f),
        }
    }
    fn expect(&self, step: &Self::Step) -> Option<Expect> {
        match step {
            Step::Base(s) => self.0.expect(s),
            Step::AdminUpgradesInACopy => Some(Expect::Succeeds),
            Step::StrangerUpgrades => Some(Expect::FailsWith(REJECTED.into())),
        }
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
}
