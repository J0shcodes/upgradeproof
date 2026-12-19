//! X4: no-change baseline, repeatable reports, and narrowly expected changes.
mod common;

use std::{collections::BTreeMap, time::Instant};

use common::{adapter, wasm, Step, Vault, VaultAdapter};
use harness::{
    call, event_text, rehearse,
    verdict::{canonical, judge, raw, Expected, Kind, Outcome, Status, Verdict},
    Branch, CallRecord, Checkpoint, Invariant, Probes, ScenarioAdapter,
};
use soroban_sdk::{
    xdr::{
        ContractEvent, ContractEventBody, ContractEventType, ContractEventV0, ContractId,
        ExtensionPoint, Int128Parts, ScAddress, ScMap, ScMapEntry, ScVal,
    },
    Address, BytesN, Env, IntoVal,
};

fn print(verdict: &Verdict) {
    println!("outcome: {:?}", verdict.outcome);
    for rule in &verdict.rejected_rules {
        println!("  rejected rule: {rule}");
    }
    for f in &verdict.findings {
        println!("  {} | {:?} | {} | {:?}", f.at, f.kind, f.what, f.status);
    }
}

/// When X4_OUT is set, keep canonical, raw and run metadata as separate files.
fn save(name: &str, report: &[Checkpoint], verdict: &Verdict, started: Instant) {
    let Ok(dir) = std::env::var("X4_OUT") else { return };
    std::fs::create_dir_all(&dir).unwrap();
    let write = |suffix: &str, text: String| {
        std::fs::write(format!("{dir}/{name}.{suffix}.txt"), text).unwrap()
    };
    write("canonical", canonical(report, verdict));
    write("raw", raw(report));
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
    write("metadata", format!("finished_unix: {:?}\nduration: {:?}\n", now, started.elapsed()));
}

fn unexpected(v: &Verdict) -> Vec<(&str, Kind, &str)> {
    let open = v.findings.iter().filter(|f| f.status == Status::Unexpected);
    open.map(|f| (f.at.as_str(), f.kind, f.what.as_str())).collect()
}

/// Written from the specification of the change, not copied from output.
fn deposited_event_rule() -> Expected {
    let a = adapter();
    let b = Branch::seeded(&a);
    let ScAddress::Contract(ContractId(vault)) = ScAddress::from(&b.fixture.id) else {
        panic!("the vault is a contract")
    };
    let int = |n: u64| ScVal::I128(Int128Parts { hi: 0, lo: n });
    let symbol = |s: &str| ScVal::Symbol(s.try_into().unwrap());
    let field = |k: &str, n| ScMapEntry { key: symbol(k), val: int(n) };
    let holder = ScVal::Address(ScAddress::from(&b.fixture.alice));
    let event = ContractEvent {
        ext: ExtensionPoint::V0,
        contract_id: Some(ContractId(vault)),
        type_: ContractEventType::Contract,
        body: ContractEventBody::V0(ContractEventV0 {
            topics: vec![symbol("deposited"), holder].try_into().unwrap(),
            data: ScVal::Map(Some(ScMap(
                vec![field("amount", 50), field("balance", 550)].try_into().unwrap(),
            ))),
        }),
    };
    Expected {
        at: "AliceDeposits(50)".into(),
        kind: Kind::Event,
        what: "event added".into(),
        control: "<absent>".into(),
        candidate: event_text(&event),
        count: 1,
        reason: "V2-C announces each deposit".into(),
    }
}

/// A4: a genuine V1 -> V1 upgrade has no unexpected differences, and repeats
/// give the same canonical report byte for byte.
#[test]
fn no_change_upgrade_is_clean_and_repeatable() {
    let a = adapter();
    let run = |name: &str| {
        let started = Instant::now();
        let report = rehearse(&a, &wasm("vault_v1"));
        let verdict = judge(&report, &[]);
        save(name, &report, &verdict, started);
        (report, verdict)
    };
    let (first, second) = (run("v1_to_v1_a"), run("v1_to_v1_b"));
    print(&first.1);
    assert_eq!(canonical(&first.0, &first.1).as_bytes(), canonical(&second.0, &second.1).as_bytes());
    assert_eq!(first.1.outcome, Outcome::Pass);
    // The upgrade call really happened, with the admin's recorded approval.
    let upgrade = first.0[1].candidate.call.as_ref().unwrap();
    assert!(upgrade.result.is_ok() && upgrade.auths.len() == 2, "{upgrade:?}");
    assert_eq!(first.0.len(), 5);
}

/// A5: the intended event is shown and allowed, and only by an exact rule.
#[test]
fn intended_event_passes_only_with_an_exact_rule() {
    let started = Instant::now();
    let report = rehearse(&adapter(), &wasm("vault_v2c_event"));
    let rule = deposited_event_rule();

    let verdict = judge(&report, &[rule.clone()]);
    print(&verdict);
    save("v1_to_v2c", &report, &verdict, started);
    assert_eq!(verdict.outcome, Outcome::Pass);
    let shown: Vec<_> =
        verdict.findings.iter().filter(|f| matches!(f.status, Status::Expected(_))).collect();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].candidate, rule.candidate);
    println!("expected change shown: {}\n  {}", shown[0].what, shown[0].candidate);

    // No rule: the same event blocks.
    let without = judge(&report, &[]);
    assert_eq!(without.outcome, Outcome::Regression);
    assert_eq!(unexpected(&without), [("AliceDeposits(50)", Kind::Event, "event added")]);

    // A rule that is off by one detail does not match, and is reported.
    let variants: [(&str, Expected); 4] = [
        ("wrong step", Expected { at: "BobWithdraws(80)".into(), ..rule.clone() }),
        ("wrong count", Expected { count: 2, ..rule.clone() }),
        ("wrong payload", Expected { candidate: rule.candidate.replace("lo: 550", "lo: 551"), ..rule.clone() }),
        ("wrong topic", Expected { candidate: rule.candidate.replace("deposited", "deposit"), ..rule.clone() }),
    ];
    for (label, wrong) in variants {
        let v = judge(&report, &[wrong]);
        println!("{label}: {:?}, {:?}", v.outcome, v.rejected_rules);
        assert_eq!((v.outcome, v.rejected_rules.len()), (Outcome::Regression, 1), "{label}");
    }
    // A rule for a change that never happens also blocks.
    let unchanged = judge(&rehearse(&adapter(), &wasm("vault_v1")), &[rule]);
    assert_eq!(unchanged.outcome, Outcome::Regression);
}

/// A5: an unrelated change is not carried through by the event rule.
#[test]
fn unrelated_change_still_blocks() {
    let report = rehearse(&adapter(), &wasm("vault_v2c_extra"));
    let verdict = judge(&report, &[deposited_event_rule()]);
    print(&verdict);
    assert_eq!(verdict.outcome, Outcome::Regression);
    assert!(verdict.rejected_rules.is_empty());
    let open = unexpected(&verdict);
    assert_eq!(open.len(), 4);
    assert!(open.iter().all(|(_, k, w)| (*k, *w) == (Kind::Observable, "vault.version")));
}

/// A5: with a rule for every single finding, broken invariants still block.
#[test]
fn invariant_failures_cannot_be_excused() {
    let report = rehearse(&adapter(), &wasm("vault_v2a_state"));
    let open = judge(&report, &[]);
    let mut rules: Vec<Expected> = vec![];
    for f in open.findings.iter().filter(|f| f.status == Status::Unexpected) {
        rules.push(Expected {
            at: f.at.clone(),
            kind: f.kind,
            what: f.what.clone(),
            control: f.control.clone(),
            candidate: f.candidate.clone(),
            count: 1,
            reason: "excuse everything".into(),
        });
    }
    let verdict = judge(&report, &rules);
    print(&verdict);
    assert_eq!(verdict.outcome, Outcome::Regression);
    let left = unexpected(&verdict);
    assert!(!left.is_empty() && left.iter().all(|(_, kind, _)| *kind == Kind::Invariant));
    // Not only because the invariant rules were refused: omit them, same result.
    rules.retain(|r| r.kind != Kind::Invariant);
    let verdict = judge(&report, &rules);
    assert!(verdict.rejected_rules.is_empty());
    assert_eq!(verdict.outcome, Outcome::Regression);
}

/// The X3 defect also reaches a blocking verdict through the same path.
#[test]
fn missing_authorization_blocks() {
    let verdict = judge(&rehearse(&adapter(), &wasm("vault_v2b_auth")), &[]);
    print(&verdict);
    assert_eq!(verdict.outcome, Outcome::Regression);
    assert!(unexpected(&verdict).contains(&("BobWithdraws(80)", Kind::Auth, "required auth")));
}

/// The vault adapter with one thing deliberately broken in the test setup.
struct Sabotaged {
    inner: VaultAdapter,
    blind: bool,
    /// Adds a probe for a function that does not exist.
    bad_probe: bool,
    wrong_admin: bool,
}

impl ScenarioAdapter for Sabotaged {
    type Fixture = Vault;
    type Step = Step;
    fn seed(&self, env: &Env) -> Vault {
        self.inner.seed(env)
    }
    fn target(&self, v: &Vault) -> Address {
        self.inner.target(v)
    }
    fn upgrade(&self, env: &Env, v: &Vault, hash: &BytesN<32>) -> CallRecord {
        if self.wrong_admin {
            return common::call_as(env, &v.mallory, &v.id, "upgrade", (hash,).into_val(env), &[]);
        }
        self.inner.upgrade(env, v, hash)
    }
    fn scenario(&self) -> Vec<Step> {
        self.inner.scenario()
    }
    fn run_step(&self, env: &Env, v: &Vault, step: &Step) -> CallRecord {
        self.inner.run_step(env, v, step)
    }
    // P2: delegate the declared step outcomes; no assertion changed.
    fn expect(&self, step: &Step) -> Option<harness::Expect> {
        self.inner.expect(step)
    }
    fn observe(&self, env: &Env, v: &Vault) -> Probes {
        let mut probes = self.inner.observe(env, v);
        if self.bad_probe {
            let result = call(env, &v.id, "no_such_function", ().into_val(env)).result;
            probes.insert("typo".into(), result);
        }
        probes
    }
    fn invariants(
        &self,
        env: &Env,
        v: &Vault,
        pre: Option<&BTreeMap<String, String>>,
    ) -> Vec<(&'static str, Invariant)> {
        if self.blind {
            return vec![("solvency", Invariant::Unavailable("could not be read".into()))];
        }
        self.inner.invariants(env, v, pre)
    }
}

/// A missing critical observation is never a pass, even with no differences,
/// and a failed upgrade is reported rather than skipped.
#[test]
fn missing_evidence_and_failed_upgrade_do_not_pass() {
    let case = |blind, bad_probe, wrong_admin| {
        let a = Sabotaged { inner: adapter(), blind, bad_probe, wrong_admin };
        rehearse(&a, &wasm("vault_v1"))
    };
    // Nothing sabotaged: the same wrapper passes.
    assert_eq!(judge(&case(false, false, false), &[]).outcome, Outcome::Pass);

    for (label, report) in [
        ("unreadable invariant", case(true, false, false)),
        ("probe failing alike in both branches", case(false, true, false)),
    ] {
        let verdict = judge(&report, &[]);
        println!("{label}: {:?}", verdict.outcome);
        assert!(unexpected(&verdict).is_empty());
        assert_eq!(verdict.outcome, Outcome::Incomplete, "{label}");
    }

    let report = case(false, false, true);
    let verdict = judge(&report, &[]);
    println!("failed upgrade:");
    print(&verdict);
    assert_eq!((verdict.outcome, report.len()), (Outcome::Regression, 2));
    assert_eq!(unexpected(&verdict), [("after upgrade", Kind::Upgrade, "upgrade call")]);
    // A rule cannot excuse it.
    let failed = verdict.findings.iter().find(|f| f.kind == Kind::Upgrade).unwrap();
    let excuse = Expected {
        at: failed.at.clone(),
        kind: failed.kind,
        what: failed.what.clone(),
        control: failed.control.clone(),
        candidate: failed.candidate.clone(),
        count: 1,
        reason: "excuse a failed upgrade".into(),
    };
    let excused = judge(&report, &[excuse]);
    println!("failed upgrade with a rule: {:?}, {:?}", excused.outcome, excused.rejected_rules);
    assert_eq!(excused.outcome, Outcome::Regression);
    assert_eq!(unexpected(&excused).len(), 1);
}
