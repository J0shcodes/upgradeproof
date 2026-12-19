//! P6 bounded repair: regression tests for adversarial review findings F1, F2
//! and F7 (adversarial review, report not published). Rules here try to waive as much
//! as the engine allows, so a block cannot depend on the declared rules.
mod common;

use std::collections::BTreeMap;

use common::{adapter, call_as, wasm, Vault, VaultAdapter};
use harness::{
    rehearse,
    verdict::{judge, Expected, Kind, Outcome, Status, Verdict},
    Branch, CallRecord, Checkpoint, EntryClass, Expect, Invariant, Probes, ScenarioAdapter,
};
use soroban_sdk::{Address, BytesN, Env, IntoVal};
use upgradeproof_examples::{
    upgrade_checks::{probe_wasm, Step as Checked, UpgradeAccess, WithUpgradeChecks, REJECTED},
    vesting::VestingAdapter,
};

const NOT_CANDIDATE: &str = "target does not run the supplied candidate";
const UNVERIFIED: &str = "target executable could not be verified";

/// One exact rule for every open finding, whatever its kind.
fn waive_everything(v: &Verdict) -> Vec<Expected> {
    let open = v.findings.iter().filter(|f| matches!(f.status, Status::Unexpected | Status::Incomplete));
    let mut rules: Vec<Expected> = vec![];
    for f in open {
        let same = |r: &&mut Expected| {
            (&r.at, r.kind, &r.what, &r.control, &r.candidate) == (&f.at, f.kind, &f.what, &f.control, &f.candidate)
        };
        match rules.iter_mut().find(same) {
            Some(r) => r.count += 1,
            None => rules.push(Expected {
                at: f.at.clone(),
                kind: f.kind,
                what: f.what.clone(),
                control: f.control.clone(),
                candidate: f.candidate.clone(),
                count: 1,
                reason: "try to waive it".into(),
            }),
        }
    }
    rules
}

/// Only the rules the engine accepts: every finding that can be waived, is.
fn waive_allowed(v: &Verdict) -> Vec<Expected> {
    use Kind::*;
    let allowed = |r: &Expected| matches!(r.kind, Storage | Observable | Event | Execution | AuthAdded | Nonce);
    waive_everything(v).into_iter().filter(allowed).collect()
}

/// What blocks once everything waivable is waived.
fn blockers(report: &[Checkpoint]) -> (Outcome, Vec<(String, Kind, String)>) {
    let v = judge(report, &waive_allowed(&judge(report, &[])));
    assert!(v.rejected_rules.is_empty(), "{:?}", v.rejected_rules);
    let open = v.findings.iter().filter(|f| matches!(f.status, Status::Unexpected | Status::Incomplete));
    (v.outcome, open.map(|f| (f.at.clone(), f.kind, f.what.clone())).collect())
}

/// A vault whose adapter reports a successful upgrade without doing it right.
#[derive(Clone, Copy, PartialEq)]
enum Fault {
    /// Calls `version` instead of `upgrade`: succeeds, changes nothing.
    NoOp,
    /// Upgrades, but to other code than the candidate.
    WrongWasm,
}

struct Faulty(Fault);

impl ScenarioAdapter for Faulty {
    type Fixture = Vault;
    type Step = common::Step;
    fn seed(&self, env: &Env) -> Vault {
        adapter().seed(env)
    }
    fn target(&self, v: &Vault) -> Address {
        v.id.clone()
    }
    fn upgrade(&self, env: &Env, v: &Vault, hash: &BytesN<32>) -> CallRecord {
        match self.0 {
            Fault::NoOp => call_as(env, &v.admin, &v.id, "version", ().into_val(env), &[]),
            Fault::WrongWasm => {
                let other = env.deployer().upload_contract_wasm(wasm("vault_v2_compat").as_slice());
                assert_ne!(&other, hash);
                adapter().upgrade(env, v, &other)
            }
        }
    }
    fn scenario(&self) -> Vec<common::Step> {
        adapter().scenario()
    }
    fn run_step(&self, env: &Env, v: &Vault, step: &common::Step) -> CallRecord {
        adapter().run_step(env, v, step)
    }
    fn expect(&self, step: &common::Step) -> Option<Expect> {
        adapter().expect(step)
    }
    fn observe(&self, env: &Env, v: &Vault) -> Probes {
        adapter().observe(env, v)
    }
    fn invariants(&self, env: &Env, v: &Vault, pre: Option<&BTreeMap<String, String>>) -> Vec<(&'static str, Invariant)> {
        adapter().invariants(env, v, pre)
    }
}

// ---- F1: the candidate must really be installed

/// The review's reproduction: both defects passed with exit 0 before the repair.
#[test]
fn f1_no_op_upgrade_blocks_and_cannot_be_waived() {
    for defective in ["vault_v2a_state", "vault_v2b_auth"] {
        let report = rehearse(&Faulty(Fault::NoOp), &wasm(defective));
        assert!(report[1].upgrade_error.is_none(), "the call itself reported success");
        let v = judge(&report, &[]);
        assert_eq!(v.outcome, Outcome::Regression, "{defective}");
        let open: Vec<_> = v.findings.iter().filter(|f| f.status == Status::Unexpected).collect();
        assert!(open.iter().all(|f| f.kind == Kind::Executable && f.what == NOT_CANDIDATE), "{open:?}");
        assert_eq!(open.len(), report.len() - 1, "every checkpoint after the upgrade");
        let waived = judge(&report, &waive_everything(&v));
        assert_eq!(waived.outcome, Outcome::Regression);
        assert!(waived.rejected_rules.iter().all(|r| r.ends_with("this kind can never be excused")));
    }
}

#[test]
fn f1_wrong_executable_blocks_and_cannot_be_waived() {
    let report = rehearse(&Faulty(Fault::WrongWasm), &wasm("vault_v2a_state"));
    let (outcome, open) = blockers(&report);
    assert_eq!(outcome, Outcome::Regression);
    assert!(open.iter().all(|(_, kind, _)| *kind == Kind::Executable), "{open:?}");
    assert!(open.iter().any(|(at, _, what)| at == "after upgrade" && what == NOT_CANDIDATE));
}

#[test]
fn f1_unavailable_verification_is_incomplete_and_cannot_be_waived() {
    let mut report = rehearse(&adapter(), &wasm("vault_v1"));
    assert_eq!(judge(&report, &[]).outcome, Outcome::Pass);
    let target = report[1].target.clone();
    let is_target = |c: &EntryClass| matches!(c, EntryClass::Instance { contract, .. } if *contract == target);
    report[1].candidate.observation.classes.retain(|_, class| !is_target(class));
    let v = judge(&report, &[]);
    assert_eq!(v.outcome, Outcome::Incomplete);
    assert!(v.findings.iter().any(|f| f.kind == Kind::Coverage && f.what == UNVERIFIED && f.at == "after upgrade"));
    assert_ne!(judge(&report, &waive_everything(&v)).outcome, Outcome::Pass);
    assert_eq!(blockers(&report).0, Outcome::Incomplete);
}

/// V1 to V1 and a real compatible upgrade still verify and pass.
#[test]
fn f1_identity_and_compatible_upgrades_still_pass() {
    for candidate in ["vault_v1", "vault_v2_compat"] {
        let report = rehearse(&adapter(), &wasm(candidate));
        assert_eq!(blockers(&report), (Outcome::Pass, vec![]), "{candidate}");
    }
}

// ---- F2: who may upgrade

fn checked_vault() -> WithUpgradeChecks<VaultAdapter> {
    WithUpgradeChecks(adapter())
}
fn checked_vesting() -> WithUpgradeChecks<VestingAdapter> {
    WithUpgradeChecks(VestingAdapter { current: wasm("vesting_v1") })
}
fn result(report: &[Checkpoint], at: &str) -> [Result<String, String>; 2] {
    let c = report.iter().find(|c| c.at == at).unwrap_or_else(|| panic!("no step {at}"));
    [&c.control, &c.candidate].map(|side| side.call.as_ref().unwrap().result.clone())
}

#[test]
fn f2_protected_upgrades_pass() {
    let reports = [
        rehearse(&checked_vault(), &wasm("vault_v1")),
        rehearse(&checked_vault(), &wasm("vault_v2_compat")),
        rehearse(&checked_vesting(), &wasm("vesting_v1")),
        rehearse(&checked_vesting(), &wasm("vesting_v2_compat")),
    ];
    for report in reports {
        assert_eq!(blockers(&report), (Outcome::Pass, vec![]));
        let ok = || Ok("Void".to_string());
        assert_eq!(result(&report, "AdminUpgradesInACopy"), [ok(), ok()]);
        let no = || Err(REJECTED.to_string());
        assert_eq!(result(&report, "StrangerUpgrades"), [no(), no()]);
    }
}

#[test]
fn f2_unprotected_upgrade_blocks() {
    let reports = [
        rehearse(&checked_vault(), &wasm("vault_v2_open_upgrade")),
        rehearse(&checked_vesting(), &wasm("vesting_v2_open_upgrade")),
    ];
    for report in reports {
        assert_eq!(result(&report, "StrangerUpgrades"), [Err(REJECTED.into()), Ok("Void".into())]);
        let (outcome, open) = blockers(&report);
        assert_eq!(outcome, Outcome::Regression);
        // The stranger's code was installed, and the admin's approval is gone.
        assert!(open.contains(&("StrangerUpgrades".into(), Kind::Executable, NOT_CANDIDATE.into())), "{open:?}");
        assert!(open.contains(&("AdminUpgradesInACopy".into(), Kind::Auth, "required auth".into())), "{open:?}");
    }
}

/// F4's trap: the stranger's call "fails as declared" when the function is gone.
/// The admin's matching call is what exposes it.
#[test]
fn f2_removed_upgrade_does_not_look_protected() {
    let report = rehearse(&checked_vault(), &wasm("vault_v2_no_upgrade"));
    assert_eq!(result(&report, "StrangerUpgrades"), [Err(REJECTED.into()), Err(REJECTED.into())]);
    assert_eq!(result(&report, "AdminUpgradesInACopy"), [Ok("Void".into()), Err(REJECTED.into())]);
    assert_eq!(judge(&report, &[]).outcome, Outcome::Regression);
    let (outcome, open) = blockers(&report);
    assert_ne!(outcome, Outcome::Pass);
    assert!(open.iter().all(|(at, _, _)| at == "AdminUpgradesInACopy"), "{open:?}");
}

/// On one branch, step by step: the admin's copy leaves the branch alone, and
/// the rejected call changes no stored entry and no probe. The host's own log
/// shows the rejection was about authorization.
fn rejected_call_changes_nothing<A: UpgradeAccess>(a: WithUpgradeChecks<A>, candidate: Option<&str>) {
    let b = Branch::seeded(&a);
    if let Some(name) = candidate {
        b.upgrade(&wasm(name)).result.unwrap();
    }
    let before = b.observe();
    let code = b.executable();
    assert_eq!(b.run_step(&Checked::AdminUpgradesInACopy).result, Ok("Void".into()));
    assert_eq!(b.observe(), before, "the copy is isolated");
    assert_eq!(b.run_step(&Checked::StrangerUpgrades).result, Err(REJECTED.into()));
    assert!(common::auth_error(&b.env).is_some(), "rejected for authorization");
    let after = b.observe();
    assert_eq!((b.executable(), &after.probes), (code, &before.probes));
    for (key, value) in &before.ledger {
        assert_eq!(after.ledger.get(key), Some(value), "{key}");
    }
    // Only the uploaded, unused WASM and the test tool's mocked account are new.
    let new: Vec<_> = after.ledger.keys().filter(|k| !before.ledger.contains_key(*k)).collect();
    for key in new {
        let class = &after.classes[key];
        let target = b.adapter.target(&b.fixture);
        let target = soroban_sdk::xdr::ScAddress::from(&target);
        match class {
            EntryClass::Code { .. } => {}
            EntryClass::Instance { contract, .. } => assert_ne!(contract, &target),
            other => panic!("unexpected new entry {key}: {other:?}"),
        }
    }
}

#[test]
fn f2_rejected_calls_change_nothing() {
    rejected_call_changes_nothing(checked_vault(), None);
    rejected_call_changes_nothing(checked_vault(), Some("vault_v2_compat"));
    rejected_call_changes_nothing(checked_vesting(), None);
    rejected_call_changes_nothing(checked_vesting(), Some("vesting_v2_compat"));
}

#[test]
fn f2_probe_wasm_differs_from_the_baseline() {
    let v1 = wasm("vault_v1");
    let probe = probe_wasm(&v1);
    assert!(probe.starts_with(&v1) && probe != v1);
}

// ---- F7: required invariants cannot disappear

const TOKENS: &str = "vault tokens == liabilities";
const HOLDERS: &str = "sum of holders == liabilities";
const PRESERVED: &str = "existing balances preserved";

fn assert_incomplete(label: &str, change: impl Fn(&mut Vec<Checkpoint>), reason: &str) {
    let mut report = rehearse(&adapter(), &wasm("vault_v1"));
    assert_eq!(judge(&report, &[]).outcome, Outcome::Pass);
    change(&mut report);
    let v = judge(&report, &[]);
    println!("{label}: {:?}", v.outcome);
    assert_eq!(v.outcome, Outcome::Incomplete, "{label}");
    assert!(v.findings.iter().any(|f| f.kind == Kind::Coverage && f.what == reason), "{label}: {:?}", v.findings);
    assert_ne!(judge(&report, &waive_everything(&v)).outcome, Outcome::Pass, "{label}: waived");
}

/// The review's reproduction (two of three dropped from the candidate at two
/// checkpoints) passed with exit 0 before the repair.
#[test]
fn f7_dropped_invariants_are_incomplete() {
    assert_incomplete("review reproduction", |r| {
        let last = r.len() - 1;
        for i in [1, last] {
            r[i].candidate.invariants.retain(|(n, _)| *n == TOKENS);
        }
    }, &format!("candidate: required invariant missing: {HOLDERS}"));
    for i in 0..5 {
        assert_incomplete(&format!("dropped at checkpoint {i}"), |r| {
            r[i].candidate.invariants.retain(|(n, _)| *n != TOKENS)
        }, &format!("candidate: required invariant missing: {TOKENS}"));
    }
    assert_incomplete("dropped from both branches after the upgrade", |r| {
        for c in &mut r[1..] {
            c.control.invariants.retain(|(n, _)| *n != HOLDERS);
            c.candidate.invariants.retain(|(n, _)| *n != HOLDERS);
        }
    }, &format!("control: required invariant missing: {HOLDERS}"));
    assert_incomplete("renamed in the candidate", |r| {
        for c in &mut r[1..] {
            c.candidate.invariants.iter_mut().filter(|(n, _)| *n == HOLDERS).for_each(|i| i.0 = "other name");
        }
    }, &format!("candidate: required invariant missing: {HOLDERS}"));
    assert_incomplete("same name twice", |r| {
        r[2].candidate.invariants.iter_mut().filter(|(n, _)| *n == HOLDERS).for_each(|i| i.0 = TOKENS)
    }, &format!("candidate: invariant name not unique: {TOKENS}"));
}

#[test]
fn f7_unevaluable_invariants_are_incomplete() {
    let set = |c: &mut Vec<(&'static str, Invariant)>, name: &str, to: Invariant| {
        c.iter_mut().filter(|(n, _)| *n == name).for_each(|i| i.1 = to.clone())
    };
    assert_incomplete("not applicable in the candidate only", |r| {
        set(&mut r[3].candidate.invariants, HOLDERS, Invariant::NotApplicable)
    }, &format!("invariant evaluated in one branch only: {HOLDERS}"));
    assert_incomplete("never evaluated after the upgrade", |r| {
        for c in &mut r[1..] {
            set(&mut c.control.invariants, HOLDERS, Invariant::NotApplicable);
            set(&mut c.candidate.invariants, HOLDERS, Invariant::NotApplicable);
        }
    }, &format!("required invariant never evaluated after the upgrade: {HOLDERS}"));
    assert_incomplete("unreadable", |r| {
        set(&mut r[3].candidate.invariants, HOLDERS, Invariant::Unavailable("read failed".into()))
    }, &format!("candidate: {HOLDERS}"));
}

/// Declared phase-specific applicability is respected: "preserved" applies only
/// straight after the upgrade, in both branches, and the run still passes.
#[test]
fn f7_declared_phases_are_respected() {
    let report = rehearse(&adapter(), &wasm("vault_v1"));
    let applies: Vec<_> = report.iter().map(|c| {
        let found = c.candidate.invariants.iter().find(|(n, _)| *n == PRESERVED).unwrap();
        found.1 != Invariant::NotApplicable
    }).collect();
    assert_eq!(applies, [false, true, false, false, false]);
    assert_eq!(judge(&report, &[]).outcome, Outcome::Pass);
}
