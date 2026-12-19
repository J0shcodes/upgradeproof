//! P2: safeguards against hollow passes. Expected outcomes are those written
//! in the stage plan (E3-E21, not published) before this file existed.
mod common;
mod vesting;

use std::collections::BTreeMap;

use common::{adapter, call_as, wasm, Step, Vault, VaultAdapter};
use harness::{
    call, classify_auth, rehearse,
    verdict::{canonical, judge, raw, Expected, Kind, Outcome, Status, Verdict},
    CallRecord, Checkpoint, Expect, Invariant, Probes, ScenarioAdapter,
};
use soroban_sdk::{Address, BytesN, Env, IntoVal};

const AUTH_REJECTED: &str = "Error(Context, InvalidAction)";

/// The vault steps, plus one enforced negative: Mallory, with only her own
/// approval, asks to withdraw Bob's funds.
enum S {
    Base(Step),
    MalloryWithdrawsForBob(i128),
}

impl std::fmt::Debug for S {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            S::Base(step) => step.fmt(f),
            S::MalloryWithdrawsForBob(n) => write!(f, "MalloryWithdrawsForBob({n})"),
        }
    }
}

/// The vault adapter with one setting changed per test.
#[derive(Default)]
struct Custom {
    no_steps: bool,
    no_invariants: bool,
    invariants_not_applicable: bool,
    no_probes: bool,
    undeclared_overdraw: bool,
    wrong_declaration: bool,
    migrate: bool,
    /// Record auth under permissive mocking, so added requirements show.
    recorded: bool,
    mallory_step: bool,
}

fn inner() -> VaultAdapter {
    adapter()
}

impl ScenarioAdapter for Custom {
    type Fixture = Vault;
    type Step = S;
    fn seed(&self, env: &Env) -> Vault {
        inner().seed(env)
    }
    fn target(&self, v: &Vault) -> Address {
        v.id.clone()
    }
    fn upgrade(&self, env: &Env, v: &Vault, hash: &BytesN<32>) -> CallRecord {
        inner().upgrade(env, v, hash)
    }
    fn migrate(&self, env: &Env, v: &Vault) -> Option<CallRecord> {
        self.migrate.then(|| call_as(env, &v.admin, &v.id, "migrate", ().into_val(env), &[]))
    }
    fn scenario(&self) -> Vec<S> {
        if self.no_steps {
            return vec![];
        }
        let mut steps: Vec<S> = inner().scenario().into_iter().map(S::Base).collect();
        if self.mallory_step {
            steps.push(S::MalloryWithdrawsForBob(10));
        }
        steps
    }
    fn run_step(&self, env: &Env, v: &Vault, step: &S) -> CallRecord {
        match step {
            S::Base(step) if self.recorded => {
                let (who, function, amount) = match step {
                    Step::AliceDeposits(n) => (&v.alice, "deposit", *n),
                    Step::BobWithdraws(n) | Step::BobOverdraws(n) => (&v.bob, "withdraw", *n),
                };
                env.mock_all_auths();
                let record = call(env, &v.id, function, (who, amount).into_val(env));
                env.set_auths(&[]);
                record
            }
            S::Base(step) => inner().run_step(env, v, step),
            S::MalloryWithdrawsForBob(n) => {
                call_as(env, &v.mallory, &v.id, "withdraw", (&v.bob, *n).into_val(env), &[])
            }
        }
    }
    fn expect(&self, step: &S) -> Option<Expect> {
        match step {
            S::Base(Step::BobOverdraws(_)) if self.undeclared_overdraw => None,
            S::Base(Step::BobWithdraws(_)) if self.wrong_declaration => {
                Some(Expect::FailsWith("Error(Contract, #2)".into()))
            }
            S::Base(step) => inner().expect(step),
            S::MalloryWithdrawsForBob(_) => Some(Expect::FailsWith(AUTH_REJECTED.into())),
        }
    }
    fn observe(&self, env: &Env, v: &Vault) -> Probes {
        if self.no_probes {
            return Probes::new();
        }
        inner().observe(env, v)
    }
    fn invariants(
        &self,
        env: &Env,
        v: &Vault,
        pre: Option<&BTreeMap<String, String>>,
    ) -> Vec<(&'static str, Invariant)> {
        if self.no_invariants {
            return vec![];
        }
        if self.invariants_not_applicable {
            return vec![("placeholder", Invariant::NotApplicable)];
        }
        // With probes switched off there is no pre-upgrade record to compare.
        let pre = if self.no_probes { None } else { pre };
        inner().invariants(env, v, pre)
    }
}

fn show(label: &str, v: &Verdict) {
    println!("== {label}: {:?} (incomplete: {})", v.outcome, v.incomplete);
    for rule in &v.rejected_rules {
        println!("  rejected rule: {rule}");
    }
    for f in v.findings.iter().filter(|f| !matches!(f.status, Status::Metadata(_))) {
        println!("  {} | {:?} | {} | {:?}", f.at, f.kind, f.what, f.status);
    }
}

fn open(v: &Verdict, status: Status) -> Vec<(String, Kind, String)> {
    let hits = v.findings.iter().filter(|f| f.status == status);
    hits.map(|f| (f.at.clone(), f.kind, f.what.clone())).collect()
}

/// Exact rules for the intended version change, from the specification.
fn version_rules(report: &[Checkpoint]) -> Vec<Expected> {
    let after: Vec<_> = report.iter().filter(|c| c.at != "before upgrade").collect();
    after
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
        .collect()
}

/// A rule that excuses one reported finding, after its shape was checked.
fn rule_for(f: &harness::verdict::Finding, reason: &str) -> Expected {
    Expected {
        at: f.at.clone(),
        kind: f.kind,
        what: f.what.clone(),
        control: f.control.clone(),
        candidate: f.candidate.clone(),
        count: 1,
        reason: reason.into(),
    }
}

fn save(name: &str, report: &[Checkpoint], verdict: &Verdict) {
    let Ok(dir) = std::env::var("P2_OUT") else { return };
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(format!("{dir}/{name}.canonical.txt"), canonical(report, verdict)).unwrap();
    std::fs::write(format!("{dir}/{name}.raw.txt"), raw(report)).unwrap();
}

fn run(a: &Custom, candidate: &str) -> (Vec<Checkpoint>, Verdict) {
    let report = rehearse(a, &wasm(candidate));
    let verdict = judge(&report, &[]);
    (report, verdict)
}

/// The wrapper itself is sound: unchanged, V1 -> V1 passes.
#[test]
fn control_wrapper_passes() {
    let (report, v) = run(&Custom::default(), "vault_v1");
    show("V1 -> V1", &v);
    assert_eq!((v.outcome, v.incomplete), (Outcome::Pass, false));
    save("v1_to_v1", &report, &v);
    let (_, v) = run(&Custom { recorded: true, ..Default::default() }, "vault_v1");
    assert_eq!(v.outcome, Outcome::Pass, "recorded-auth wrapper");
    let (_, v) = run(&Custom { mallory_step: true, ..Default::default() }, "vault_v1");
    assert_eq!(v.outcome, Outcome::Pass, "enforced negative step, V1");
}

/// E3-E8: thin or wrong coverage never passes.
#[test]
fn thin_coverage_is_incomplete() {
    let cases: [(&str, Custom, &str); 6] = [
        ("E3 no steps", Custom { no_steps: true, ..Default::default() }, "scenario has no steps"),
        ("E4 no invariants", Custom { no_invariants: true, ..Default::default() }, "no invariant evaluated after the upgrade"),
        ("E5 invariants not applicable", Custom { invariants_not_applicable: true, ..Default::default() }, "no invariant evaluated after the scenario"),
        ("E6 no probes", Custom { no_probes: true, ..Default::default() }, "no probes recorded"),
        ("E7 undeclared failure", Custom { undeclared_overdraw: true, ..Default::default() }, "step failed in both branches without a declared failure"),
        ("E8 wrong declaration", Custom { wrong_declaration: true, ..Default::default() }, "control: step did not behave as declared"),
    ];
    for (label, adapter, reason) in cases {
        let (report, v) = run(&adapter, "vault_v1");
        show(label, &v);
        assert_eq!(v.outcome, Outcome::Incomplete, "{label}");
        let gaps = open(&v, Status::Incomplete);
        assert!(gaps.iter().any(|(_, k, w)| *k == Kind::Coverage && w == reason), "{label}: {gaps:?}");
        if label.starts_with("E3") {
            save("no_steps", &report, &v);
        }
    }
}

/// E9: a regression with missing evidence is 1, flagged incomplete.
#[test]
fn regression_with_missing_evidence_is_one_and_flagged() {
    let (report, v) = run(&Custom::default(), "vault_v2a_state");
    show("E9 V2-A", &v);
    assert_eq!((v.outcome, v.incomplete), (Outcome::Regression, true));
    let text = canonical(&report, &v);
    assert!(text.starts_with("outcome: Regression (1)\nincomplete evidence: yes\n"));
    assert!(open(&v, Status::Incomplete).contains(&(
        "BobWithdraws(80)".into(),
        Kind::Coverage,
        "auth and events not comparable".into()
    )));
    save("v1_to_v2a", &report, &v);
}

/// E10: an enforced negative step inside the gate. Mallory cannot withdraw
/// Bob's funds on V1 or compatible V2; on V2-B she can, and the run blocks.
#[test]
fn enforced_negative_step() {
    let a = Custom { mallory_step: true, ..Default::default() };
    let (report, compat) = run(&a, "vault_v2_compat");
    let compat = judge(&report, &version_rules(&report));
    show("E10 compatible", &compat);
    assert_eq!(compat.outcome, Outcome::Pass);

    let (report, v) = run(&a, "vault_v2b_auth");
    show("E10 V2-B", &v);
    assert_eq!(v.outcome, Outcome::Regression);
    let step = report.iter().find(|c| c.at == "MalloryWithdrawsForBob(10)").unwrap();
    assert_eq!(step.control.call.as_ref().unwrap().result, Err(AUTH_REJECTED.into()));
    assert!(step.candidate.call.as_ref().unwrap().result.is_ok());
    assert!(open(&v, Status::Unexpected).contains(&(
        "MalloryWithdrawsForBob(10)".into(),
        Kind::Execution,
        "candidate: declared outcome not met".into()
    )));
    save("v1_to_v2b_enforced", &report, &v);
}

/// E11-E13: migrations.
#[test]
fn migrations() {
    let a = Custom { migrate: true, ..Default::default() };
    let report = rehearse(&a, &wasm("vault_v2m_ok"));
    let ats: Vec<_> = report.iter().map(|c| c.at.as_str()).collect();
    assert_eq!(ats, ["before upgrade", "after upgrade", "after migration", "AliceDeposits(50)", "BobWithdraws(80)", "BobOverdraws(10000)"]);
    let ok = judge(&report, &version_rules(&report));
    show("E11 migration succeeds", &ok);
    assert_eq!((ok.outcome, ok.incomplete), (Outcome::Pass, false));
    save("v1_to_v2m_ok", &report, &ok);

    let report = rehearse(&a, &wasm("vault_v2m_fail"));
    let v = judge(&report, &version_rules(&report));
    show("E12 migration fails", &v);
    assert_eq!(report.len(), 3, "replay stops after the failed migration");
    assert_eq!(report[2].migration_error.as_deref(), Some("Error(Contract, #3)"));
    assert_eq!(v.outcome, Outcome::Regression);
    let failed = v.findings.iter().find(|f| f.kind == Kind::Migration).unwrap();
    save("v1_to_v2m_fail", &report, &v);
    let excused = judge(&report, &[rule_for(failed, "try to excuse a failed migration")]);
    show("E12 with a rule", &excused);
    assert_eq!(excused.outcome, Outcome::Regression);
    assert!(excused.rejected_rules[0].ends_with("this kind can never be excused"));

    let report = rehearse(&a, &wasm("vault_v2_compat"));
    let v = judge(&report, &version_rules(&report));
    show("E13 migration declared, candidate has none", &v);
    assert_eq!((v.outcome, report.len()), (Outcome::Regression, 3));
}

/// E14-E16: a purely added requirement blocks by default and may be excused
/// only by exact rules; a changed signer can never be excused.
#[test]
fn auth_additions_and_modifications() {
    let a = Custom { recorded: true, ..Default::default() };
    let report = rehearse(&a, &wasm("vault_v2_cosign"));
    let v = judge(&report, &version_rules(&report));
    show("E14 added requirement, no rule", &v);
    assert_eq!(v.outcome, Outcome::Regression);
    let added: Vec<_> = v.findings.iter().filter(|f| f.kind == Kind::AuthAdded).collect();
    assert_eq!(added.len(), 1);
    let f = added[0];
    // The shape the specification predicts, checked before any rule is built.
    assert_eq!((f.at.as_str(), f.what.as_str(), f.control.as_str()), ("AliceDeposits(50)", "auth added", "<absent>"));
    // Exactly one new signer tree, for the deposit call.
    assert_eq!(f.candidate.lines().filter(|l| l.ends_with(" authorizes")).count(), 1);
    assert!(f.candidate.contains(".Symbol(deposit)("), "{}", f.candidate);
    assert!(!v.findings.iter().any(|f| f.kind == Kind::Auth), "not misread as a modification");

    // Excuse the addition, and the replay-protection entries it causes.
    let mut rules = version_rules(&report);
    rules.push(rule_for(f, "V2 requires admin co-signature on deposits"));
    for n in v.findings.iter().filter(|f| f.status == Status::Unexpected && f.kind == Kind::Nonce) {
        rules.push(rule_for(n, "admin co-signature uses an admin nonce"));
    }
    let excused = judge(&report, &rules);
    show("E15 added requirement, exact rules", &excused);
    assert!(excused.rejected_rules.is_empty(), "{:?}", excused.rejected_rules);
    assert_eq!(excused.outcome, Outcome::Pass);
    assert!(excused.findings.iter().any(|f| f.kind == Kind::AuthAdded && matches!(f.status, Status::Expected(_))));
    save("v1_to_v2_cosign_excused", &report, &excused);

    let report = rehearse(&a, &wasm("vault_v2_signer"));
    let v = judge(&report, &version_rules(&report));
    show("E16 modified signer", &v);
    assert_eq!(v.outcome, Outcome::Regression);
    let changed: Vec<_> = v.findings.iter().filter(|f| f.kind == Kind::Auth).collect();
    assert_eq!(changed.len(), 1);
    assert_eq!((changed[0].at.as_str(), changed[0].what.as_str()), ("BobWithdraws(80)", "required auth"));
    assert!(!v.findings.iter().any(|f| f.kind == Kind::AuthAdded), "not misread as an addition");
    let mut rules = version_rules(&report);
    rules.push(rule_for(changed[0], "try to excuse a changed signer"));
    let still = judge(&report, &rules);
    assert_eq!(still.outcome, Outcome::Regression);
    assert!(still.rejected_rules.iter().any(|r| r.ends_with("this kind can never be excused")));
    save("v1_to_v2_signer", &report, &v);
}

/// E17: before P2 an exact rule could excuse V2-B's missing requirement.
#[test]
fn removed_requirement_cannot_be_excused() {
    let (report, v) = run(&Custom::default(), "vault_v2b_auth");
    let removed = v.findings.iter().find(|f| f.kind == Kind::Auth).unwrap();
    let mut rules = vec![rule_for(removed, "try to excuse a removed requirement")];
    for f in v.findings.iter().filter(|f| f.status == Status::Unexpected && f.kind == Kind::Nonce) {
        rules.push(rule_for(f, "its nonce"));
    }
    let still = judge(&report, &rules);
    show("E17 V2-B with rules", &still);
    assert_eq!(still.outcome, Outcome::Regression);
    assert!(still.rejected_rules.iter().any(|r| r.contains("Auth") && r.ends_with("this kind can never be excused")));
}

/// E18: the classifier on synthetic recorded trees.
#[test]
fn auth_classifier() {
    let tree = |lines: &[&str]| lines.iter().map(|l| l.to_string()).collect::<Vec<_>>();
    let bob = tree(&["bob authorizes", "  vault.withdraw(bob, 80)"]);
    let cases: [(&str, Vec<String>, Option<&str>); 7] = [
        ("identical", bob.clone(), None),
        ("removed", vec![], Some("required auth")),
        ("added signer", [bob.clone(), tree(&["admin authorizes", "  vault.withdraw(bob, 80)"])].concat(), Some("auth added")),
        ("changed signer", tree(&["admin authorizes", "  vault.withdraw(bob, 80)"]), Some("required auth")),
        ("changed arguments", tree(&["bob authorizes", "  vault.withdraw(bob, 81)"]), Some("required auth")),
        ("added nesting under same signer", tree(&["bob authorizes", "  vault.withdraw(bob, 80)", "    token.transfer(bob, 80)"]), Some("required auth")),
        ("reordered", tree(&["carol authorizes", "  x()", "bob authorizes", "  vault.withdraw(bob, 80)"]), Some("required auth")),
    ];
    for (label, candidate, want) in cases {
        let control = if label == "reordered" {
            [bob.clone(), tree(&["carol authorizes", "  x()"])].concat()
        } else {
            bob.clone()
        };
        let got = classify_auth(&control, &candidate).map(|(what, _, _)| what);
        println!("{label}: {got:?}");
        assert_eq!(got.as_deref(), want, "{label}");
    }
}

/// E19: malformed, stale and duplicate rules are refused and block.
#[test]
fn malformed_and_stale_rules_block() {
    let report = rehearse(&Custom::default(), &wasm("vault_v2_compat"));
    let good = version_rules(&report);
    assert_eq!(judge(&report, &good).outcome, Outcome::Pass);
    let with = |change: &dyn Fn(&mut Vec<Expected>)| {
        let mut rules = good.clone();
        change(&mut rules);
        judge(&report, &rules)
    };
    let cases: [(&str, Box<dyn Fn(&mut Vec<Expected>)>, &str); 5] = [
        ("no reason", Box::new(|r| r[0].reason = " ".into()), "malformed rule: no reason given"),
        ("empty subject", Box::new(|r| r[0].what = "".into()), "malformed rule: empty checkpoint or subject"),
        ("count 0", Box::new(|r| r[0].count = 0), "malformed rule: count must be at least 1"),
        ("duplicate", Box::new(|r| r.push(r[0].clone())), "malformed rule: duplicate of an earlier rule"),
        ("stale", Box::new(|r| r.push(Expected { at: "NoSuchStep".into(), ..r[0].clone() })), "expected 1 match(es), found 0"),
    ];
    for (label, change, message) in cases {
        let v = with(&*change);
        println!("{label}: {:?} {:?}", v.outcome, v.rejected_rules);
        assert_eq!(v.outcome, Outcome::Regression, "{label}");
        assert!(v.rejected_rules.iter().any(|r| r.ends_with(message)), "{label}");
    }
}

/// E20: the vesting results are unchanged by P2, and the units defect is now
/// also flagged as having incomplete evidence (claims fail in one branch).
#[test]
fn vesting_unchanged_and_units_flagged() {
    let v1 = judge(&rehearse(&vesting::adapter(), &wasm("vesting_v1")), &[]);
    assert_eq!((v1.outcome, v1.incomplete), (Outcome::Pass, false));
    let rules = |report: &[Checkpoint]| -> Vec<Expected> {
        report[1..].iter().map(|c| Expected {
            at: c.at.clone(),
            kind: Kind::Observable,
            what: "vesting.version".into(),
            control: "Ok(\"U32(1)\")".into(),
            candidate: "Ok(\"U32(2)\")".into(),
            count: 1,
            reason: "V2 reports its version".into(),
        }).collect()
    };
    let report = rehearse(&vesting::adapter(), &wasm("vesting_v2_compat"));
    let compat = judge(&report, &rules(&report));
    assert_eq!((compat.outcome, compat.incomplete), (Outcome::Pass, false));
    let report = rehearse(&vesting::adapter(), &wasm("vesting_v2_units"));
    let units = judge(&report, &rules(&report));
    show("E20 vesting units", &units);
    assert_eq!((units.outcome, units.incomplete), (Outcome::Regression, true));
}
