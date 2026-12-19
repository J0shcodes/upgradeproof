//! X5: rehearse on state imported from testnet. Everything here is a LOCAL
//! simulation on a copy; nothing is sent to any network.
mod common;

use std::collections::BTreeMap;

use common::{names, print, wasm, Step, Vault, VaultAdapter};
use harness::{
    call, rehearse,
    verdict::{judge, Expected, Kind, Outcome},
    Branch, CallRecord, Invariant, Probes, ScenarioAdapter,
};
use soroban_sdk::{
    testutils::EnvTestConfig,
    token::TokenClient,
    Address, BytesN, Env, IntoVal, Val, Vec as SVec,
};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../evidence/x5");

fn read_kv(file: &str) -> BTreeMap<String, String> {
    let text = std::fs::read_to_string(format!("{DIR}/{file}")).expect(file);
    let pairs = text.lines().filter_map(|l| l.split_once('='));
    pairs.map(|(k, v)| (k.into(), v.into())).collect()
}

/// The X1 vault adapter, started from the snapshot. Imported accounts are real
/// testnet accounts whose keys are not used, so approvals are RECORDED here,
/// not verified.
struct Imported {
    inner: VaultAdapter,
    ids: BTreeMap<String, String>,
}

fn imported() -> Imported {
    Imported {
        inner: VaultAdapter { current: wasm("vault_v1"), migrates: false },
        ids: read_kv("manifest.env"),
    }
}

fn recorded(env: &Env, contract: &Address, function: &str, args: SVec<Val>) -> CallRecord {
    env.mock_all_auths();
    let record = call(env, contract, function, args);
    env.set_auths(&[]);
    record
}

impl ScenarioAdapter for Imported {
    type Fixture = Vault;
    type Step = Step;

    fn environment(&self) -> Env {
        let mut env = Env::from_ledger_snapshot_file(format!("{DIR}/snapshot.json"));
        env.set_config(EnvTestConfig { capture_snapshot_at_drop: false });
        env
    }
    /// Nothing is deployed or written: the state is already there.
    fn seed(&self, env: &Env) -> Vault {
        let at = |k: &str| Address::from_str(env, &self.ids[k]);
        Vault {
            id: at("VAULT"),
            token: at("TOKEN"),
            admin: at("ADMIN"),
            alice: at("ALICE"),
            bob: at("BOB"),
            mallory: at("MALLORY"),
        }
    }
    fn target(&self, v: &Vault) -> Address {
        v.id.clone()
    }
    fn upgrade(&self, env: &Env, v: &Vault, hash: &BytesN<32>) -> CallRecord {
        recorded(env, &v.id, "upgrade", (hash,).into_val(env))
    }
    fn scenario(&self) -> Vec<Step> {
        self.inner.scenario()
    }
    fn run_step(&self, env: &Env, v: &Vault, step: &Step) -> CallRecord {
        match step {
            Step::AliceDeposits(n) => recorded(env, &v.id, "deposit", (&v.alice, *n).into_val(env)),
            Step::BobWithdraws(n) | Step::BobOverdraws(n) => {
                recorded(env, &v.id, "withdraw", (&v.bob, *n).into_val(env))
            }
        }
    }
    // P2: delegate the declared step outcomes; no assertion changed.
    fn expect(&self, step: &Step) -> Option<harness::Expect> {
        self.inner.expect(step)
    }
    fn observe(&self, env: &Env, v: &Vault) -> Probes {
        self.inner.observe(env, v)
    }
    fn invariants(
        &self,
        env: &Env,
        v: &Vault,
        pre: Option<&BTreeMap<String, String>>,
    ) -> Vec<(&'static str, Invariant)> {
        self.inner.invariants(env, v, pre)
    }
}

#[test]
fn imports_match_testnet_and_are_independent() {
    let a = imported();
    let observed = read_kv("observed_testnet.txt");
    let (one, two) = (Branch::seeded(&a), Branch::seeded(&a));
    assert_eq!(one.observe(), two.observe());
    println!("imported ledger {}, {} entries", one.env.ledger().sequence(), one.observe().ledger.len());

    for b in [&one, &two] {
        let (env, v) = (&b.env, &b.fixture);
        let number = |f: &str, args: SVec<Val>| {
            env.invoke_contract::<i128>(&v.id, &soroban_sdk::Symbol::new(env, f), args).to_string()
        };
        let token = TokenClient::new(env, &v.token);
        let got = [
            ("vault.alice", number("balance", (&v.alice,).into_val(env))),
            ("vault.bob", number("balance", (&v.bob,).into_val(env))),
            ("vault.liabilities", number("liabilities", ().into_val(env))),
            ("token.vault", token.balance(&v.id).to_string()),
            ("token.alice", token.balance(&v.alice).to_string()),
            ("token.bob", token.balance(&v.bob).to_string()),
        ];
        for (name, value) in got {
            println!("  {name}: testnet {} | imported {value}", observed[name]);
            assert_eq!(value, observed[name], "{name}");
        }
        let admin: Address = env.invoke_contract(&v.id, &soroban_sdk::Symbol::new(env, "admin"), ().into_val(env));
        assert_eq!(admin, Address::from_str(env, &observed["vault.admin"]));
        let version: u32 = env.invoke_contract(&v.id, &soroban_sdk::Symbol::new(env, "version"), ().into_val(env));
        assert_eq!(version.to_string(), observed["vault.version"]);
        // The testnet code is the local V1 artifact.
        let hash = env.deployer().upload_contract_wasm(a.inner.current.as_slice());
        assert_eq!(b.executable(), format!("{:?}", Some(soroban_sdk::Executable::Wasm(hash))));
    }
    let before = two.observe();
    one.run_step(&Step::AliceDeposits(50)).result.unwrap();
    assert_ne!(one.observe(), before);
    assert_eq!(two.observe(), before);
}

#[test]
fn compatible_upgrade_on_imported_state_passes() {
    let a = imported();
    let report = rehearse(&a, &wasm("vault_v2_compat"));
    print(&report);
    // The one intended difference, ruled on at each checkpoint it appears.
    let rules: Vec<Expected> = report[1..]
        .iter()
        .map(|c| Expected {
            at: c.at.clone(),
            kind: Kind::Observable,
            what: "vault.version".into(),
            control: "Ok(\"U32(1)\")".into(),
            candidate: "Ok(\"U32(2)\")".into(),
            count: 1,
            reason: "V2 reports its version".into(),
        })
        .collect();
    let verdict = judge(&report, &rules);
    println!("outcome {:?}, rejected rules {:?}", verdict.outcome, verdict.rejected_rules);
    for f in verdict.findings.iter().filter(|f| f.status == harness::verdict::Status::Unexpected) {
        println!("  unexpected: {} {:?} {}", f.at, f.kind, f.what);
    }
    assert_eq!(verdict.outcome, Outcome::Pass);
}

#[test]
fn state_regression_is_detected_on_imported_state() {
    let report = rehearse(&imported(), &wasm("vault_v2a_state"));
    let after = &report[1];
    print(&report[1..2]);
    assert_eq!(names(&after.observable), ["vault.alice", "vault.bob", "vault.version"]);
    assert_eq!(after.invariants.len(), 2);
    assert_eq!(judge(&report, &[]).outcome, Outcome::Regression);
}

#[test]
fn upgrade_without_credentials_is_rejected_on_imported_state() {
    let a = imported();
    let b = Branch::seeded(&a);
    let code = b.executable();
    let hash = b.env.deployer().upload_contract_wasm(wasm("vault_v2_compat").as_slice());
    assert_eq!(common::auth_error(&b.env), None);
    let r = call(&b.env, &b.fixture.id, "upgrade", (&hash,).into_val(&b.env));
    println!("no credentials -> {:?}", r.result);
    assert!(r.result.is_err() && common::auth_error(&b.env).is_some());
    assert_eq!(b.executable(), code);
}
