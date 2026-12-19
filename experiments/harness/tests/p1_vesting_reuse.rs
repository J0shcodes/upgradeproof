//! P1: the unchanged core (`rehearse`, `judge`) applied to a second,
//! different contract. Expected values were written down before the code (stage report, not published),
//! written before the contracts existed.
mod common;
mod vesting;

use common::wasm;
use harness::{
    call, rehearse,
    verdict::{canonical, judge, raw, Expected, Kind, Outcome, Status, Verdict},
    Branch, Checkpoint,
};
use soroban_sdk::{
    xdr::{Int128Parts, ScVal},
    IntoVal,
};
use vesting::{adapter, claim, set_time, Claim};

const NOTHING_TO_CLAIM: &str = "Error(Contract, #4)";

fn i128_text(n: u64) -> String {
    format!("{:?}", ScVal::I128(Int128Parts { hi: 0, lo: n }))
}

/// The probe text for a successful i128 contract read, as the adapter records it.
/// (Token and ledger probes are stored as bare numbers.)
fn probe_i128(n: u64) -> String {
    format!("{:?}", Ok::<String, String>(i128_text(n)))
}

fn show(verdict: &Verdict) {
    println!("outcome: {:?}", verdict.outcome);
    for rule in &verdict.rejected_rules {
        println!("  rejected rule: {rule}");
    }
    for f in &verdict.findings {
        println!("  {} | {:?} | {} | {:?}", f.at, f.kind, f.what, f.status);
        if f.status == Status::Unexpected {
            println!("      control:   {}\n      candidate: {}", f.control, f.candidate);
        }
    }
}

fn unexpected(v: &Verdict) -> Vec<(&str, Kind, &str)> {
    let open = v.findings.iter().filter(|f| f.status == Status::Unexpected);
    open.map(|f| (f.at.as_str(), f.kind, f.what.as_str())).collect()
}

/// The intended compatible change, written from the specification (A2):
/// `vesting.version` reads 1 on the control and 2 on the candidate.
fn version_rules(report: &[Checkpoint]) -> Vec<Expected> {
    report[1..]
        .iter()
        .map(|c| Expected {
            at: c.at.clone(),
            kind: Kind::Observable,
            what: "vesting.version".into(),
            control: "Ok(\"U32(1)\")".into(),
            candidate: "Ok(\"U32(2)\")".into(),
            count: 1,
            reason: "V2 reports its version".into(),
        })
        .collect()
}

/// When P1_OUT is set, keep canonical and raw reports as files.
fn save(name: &str, report: &[Checkpoint], verdict: &Verdict) {
    let Ok(dir) = std::env::var("P1_OUT") else { return };
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(format!("{dir}/{name}.canonical.txt"), canonical(report, verdict)).unwrap();
    std::fs::write(format!("{dir}/{name}.raw.txt"), raw(report)).unwrap();
}

#[test]
fn seeded_state_matches_hand_computation() {
    let a = adapter();
    let b = Branch::seeded(&a);
    let p = b.observe().probes;
    assert_eq!(p["ledger.timestamp"], (vesting::T0 + 500).to_string());
    assert_eq!(p["vesting.alice.claimable"], probe_i128(250));
    assert_eq!(p["vesting.bob.claimable"], probe_i128(225));
    assert_eq!(p["vesting.locked"], probe_i128(1350));
    for (probe, value) in [
        ("token.contract", "1350"),
        ("token.admin", "400"),
        ("token.alice", "250"),
        ("token.bob", "0"),
    ] {
        assert_eq!(p[probe], value, "{probe}");
    }
    assert!(p["vesting.alice.schedule"].contains("lo: 250"), "alice released 250");
    let invariants = a_invariants(&b);
    assert!(invariants.iter().all(|(_, i)| matches!(i, harness::Invariant::Held | harness::Invariant::NotApplicable)), "{invariants:?}");
}

fn a_invariants(b: &Branch<vesting::VestingAdapter>) -> Vec<(&'static str, harness::Invariant)> {
    use harness::ScenarioAdapter;
    b.adapter.invariants(&b.env, &b.fixture, None)
}

/// The scenario's step results on V1 itself, against the hand-computed table (A4).
#[test]
fn v1_scenario_matches_hand_computation() {
    let a = adapter();
    let b = Branch::seeded(&a);
    let results: Vec<_> = a_scenario(&a).iter().map(|s| b.run_step(s).result).collect();
    println!("{results:?}");
    assert_eq!(results[0], Ok(i128_text(350)));
    assert_eq!(results[1], Ok(i128_text(300)));
    assert_eq!(results[2], Err(NOTHING_TO_CLAIM.into()));
    assert_eq!(results[3], Ok(i128_text(400)));
    assert_eq!(results[4], Ok(i128_text(300)));
    let p = b.observe().probes;
    assert_eq!(p["vesting.locked"], probe_i128(0));
    assert_eq!(p["token.alice"], "1000");
    assert_eq!(p["token.bob"], "600");
}

fn a_scenario(a: &vesting::VestingAdapter) -> Vec<Claim> {
    use harness::ScenarioAdapter;
    a.scenario()
}

/// The defect, checked against hand-computed values (A4), outside the core.
#[test]
fn units_defect_matches_hand_computation() {
    let a = adapter();
    let b = Branch::seeded(&a);
    b.upgrade(&wasm("vesting_v2_units")).result.unwrap();
    let p = b.observe().probes;
    assert_eq!(p["vesting.alice.claimable"], probe_i128(750));
    assert_eq!(p["vesting.bob.claimable"], probe_i128(600));
    assert_eq!(p["vesting.locked"], probe_i128(1350));
    let results: Vec<_> = a_scenario(&a).iter().map(|s| b.run_step(s).result).collect();
    println!("{results:?}");
    assert_eq!(results[0], Ok(i128_text(750)));
    assert_eq!(results[1], Ok(i128_text(600)));
    for r in &results[2..] {
        assert_eq!(*r, Err(NOTHING_TO_CLAIM.into()));
    }
}

/// UP02 for vesting: genuine in-place upgrade, no reinitialisation, isolated control.
#[test]
fn upgrade_is_in_place_and_control_is_isolated() {
    let a = adapter();
    let (control, candidate) = (Branch::seeded(&a), Branch::seeded(&a));
    let before = candidate.observe();
    assert_eq!(control.observe(), before, "branches start equivalent");
    let (id, code) = (candidate.fixture.id.clone(), candidate.executable());

    let compat = wasm("vesting_v2_compat");
    candidate.upgrade(&compat).result.unwrap();
    let hash = candidate.env.deployer().upload_contract_wasm(compat.as_slice());
    let after = candidate.observe();
    println!("code {code} -> {}", candidate.executable());
    assert_eq!(candidate.fixture.id, id, "same address");
    assert_ne!(candidate.executable(), code);
    assert_eq!(candidate.executable(), format!("{:?}", Some(soroban_sdk::Executable::Wasm(hash))));
    // A constructor rerun would reset `locked` to 0; nothing but version may change.
    let changed: Vec<_> = before.probes.keys().filter(|k| before.probes[*k] != after.probes[*k]).collect();
    assert_eq!(changed, ["vesting.version"]);
    assert_eq!(control.observe(), before, "control unaffected by the candidate upgrade");

    // And a candidate-only transaction does not reach the control either.
    set_time(&candidate.env, 600);
    claim(&candidate.env, &candidate.fixture, &candidate.fixture.alice).result.unwrap();
    assert_eq!(control.observe(), before);
}

#[test]
fn upgrade_without_admin_credentials_is_rejected() {
    let a = adapter();
    let b = Branch::seeded(&a);
    let code = b.executable();
    let hash = b.env.deployer().upload_contract_wasm(wasm("vesting_v2_compat").as_slice());
    let r = call(&b.env, &b.fixture.id, "upgrade", (&hash,).into_val(&b.env));
    println!("no credentials -> {:?}", r.result);
    assert!(r.result.is_err() && common::auth_error(&b.env).is_some());
    let r = common::call_as(&b.env, &b.fixture.mallory, &b.fixture.id, "upgrade", (&hash,).into_val(&b.env), &[]);
    println!("mallory -> {:?}", r.result);
    assert!(r.result.is_err());
    assert_eq!(b.executable(), code);
}

/// UP03 for vesting, and repeatability of the canonical report.
#[test]
fn v1_to_v1_is_clean_and_repeatable() {
    let a = adapter();
    let report = rehearse(&a, &wasm("vesting_v1"));
    let verdict = judge(&report, &[]);
    show(&verdict);
    assert_eq!(verdict.outcome, Outcome::Pass);
    let again = rehearse(&a, &wasm("vesting_v1"));
    assert_eq!(canonical(&report, &verdict), canonical(&again, &judge(&again, &[])));
    assert_eq!(raw(&report), raw(&again));
    save("v1_to_v1", &report, &verdict);
}

#[test]
fn compatible_upgrade_passes_only_with_the_exact_rule() {
    let report = rehearse(&adapter(), &wasm("vesting_v2_compat"));
    let bare = judge(&report, &[]);
    show(&bare);
    assert_eq!(bare.outcome, Outcome::Regression);
    let open = unexpected(&bare);
    assert!(!open.is_empty() && open.iter().all(|(_, k, w)| *k == Kind::Observable && *w == "vesting.version"));

    let verdict = judge(&report, &version_rules(&report));
    show(&verdict);
    assert_eq!(verdict.outcome, Outcome::Pass);
    assert!(verdict.rejected_rules.is_empty());
    save("v1_to_v2_compat", &report, &verdict);
}

#[test]
fn units_defect_blocks() {
    let report = rehearse(&adapter(), &wasm("vesting_v2_units"));
    let verdict = judge(&report, &version_rules(&report));
    show(&verdict);
    assert_eq!(verdict.outcome, Outcome::Regression);
    save("v1_to_v2_units", &report, &verdict);

    let after = &report[1];
    assert_eq!(after.at, "after upgrade");
    let observable: Vec<_> = after.observable.iter().map(|(w, _, _)| w.as_str()).collect();
    assert_eq!(observable, ["vesting.alice.claimable", "vesting.bob.claimable", "vesting.version"]);
    let violated: Vec<_> = after.invariants.iter().map(|(n, _)| *n).collect();
    assert_eq!(
        violated,
        ["alice: claimable matches schedule", "bob: claimable matches schedule", "schedules preserved"]
    );
    // Conservation alone misses this defect straight after the upgrade.
    assert!(after.candidate.invariants.iter().any(|(n, i)| *n == "tokens == locked" && *i == harness::Invariant::Held));

    let step1 = &report[2];
    assert_eq!(step1.at, "Claim(1, Alice, 600)");
    assert!(step1.invariants.iter().any(|(n, _)| *n == "alice: no over-release"));
}

#[test]
fn units_defect_cannot_be_excused() {
    let report = rehearse(&adapter(), &wasm("vesting_v2_units"));
    let first = judge(&report, &[]);
    // A rule for every excusable finding still leaves the invariant failures.
    let rules: Vec<Expected> = first
        .findings
        .iter()
        .filter(|f| f.status == Status::Unexpected && f.kind != Kind::Invariant)
        .map(|f| Expected {
            at: f.at.clone(),
            kind: f.kind,
            what: f.what.clone(),
            control: f.control.clone(),
            candidate: f.candidate.clone(),
            count: first
                .findings
                .iter()
                .filter(|g| (&g.at, g.kind, &g.what, &g.control, &g.candidate) == (&f.at, f.kind, &f.what, &f.control, &f.candidate))
                .count(),
            reason: "attempt to excuse everything".into(),
        })
        .collect::<Vec<_>>()
        .into_iter()
        .fold(vec![], |mut acc: Vec<Expected>, r| {
            if !acc.iter().any(|x| (&x.at, x.kind, &x.what, &x.control, &x.candidate) == (&r.at, r.kind, &r.what, &r.control, &r.candidate)) {
                acc.push(r);
            }
            acc
        });
    let verdict = judge(&report, &rules);
    show(&verdict);
    assert_eq!(verdict.outcome, Outcome::Regression);
    let open = unexpected(&verdict);
    assert!(!open.is_empty() && open.iter().all(|(_, k, _)| *k == Kind::Invariant), "{open:?}");
}

