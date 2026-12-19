//! P6 independent challenge, run through the unchanged engine. Every expected
//! number is transcribed from EXPECTED_RESULTS.md in the challenge package,
//! which was fixed before any execution. Tests named `v1_` run no candidate.
mod common;

use common::wasm;
use harness::{
    call, rehearse,
    verdict::{canonical, judge, raw, Expected, Kind, Outcome, Status, Verdict},
    Branch, Checkpoint, Invariant, ScenarioAdapter, Side,
};
use soroban_sdk::{
    xdr::{Int128Parts, ScMap, ScMapEntry, ScVal},
    IntoVal,
};
use upgradeproof_examples::vesting_checkpoint::*;

fn adapter() -> VestingCheckpointAdapter {
    VestingCheckpointAdapter { current: wasm("vesting_v1") }
}

fn int(n: i128) -> ScVal {
    ScVal::I128(Int128Parts { hi: 0, lo: n as u64 })
}
fn ok(v: &ScVal) -> String {
    format!("{:?}", Ok::<_, String>(format!("{v:?}")))
}
fn schedule((total, start, duration): (i128, u64, u64), released: i128) -> ScVal {
    let field = |k: &str, val| ScMapEntry { key: ScVal::Symbol(k.try_into().unwrap()), val };
    ScVal::Map(Some(ScMap(
        vec![
            field("duration", ScVal::U64(duration)),
            field("released", int(released)),
            field("start", ScVal::U64(start)),
            field("total", int(total)),
        ]
        .try_into()
        .unwrap(),
    )))
}

/// [alice released, alice claimable, bob released, bob claimable, locked]
type Row = [i128; 5];
const BEFORE: Row = [400, 200, 133, 66, 1466];
const SPEC: [(Option<i128>, Row); 6] = [
    (Some(200), [600, 0, 133, 66, 1266]),
    (None, [600, 0, 133, 66, 1266]),
    (Some(366), [600, 400, 499, 0, 900]),
    (Some(400), [1000, 0, 499, 0, 500]),
    (Some(500), [1000, 0, 999, 0, 0]),
    (None, [1000, 0, 999, 0, 0]),
];
const DEFECTIVE: [(Option<i128>, Row); 6] = [
    (Some(600), [1000, 0, 133, 66, 866]),
    (None, [1000, 0, 133, 66, 866]),
    (Some(499), [1000, 0, 632, 0, 367]),
    (None, [1000, 0, 632, 0, 367]),
    (None, [1000, 0, 632, 367, 367]),
    (None, [1000, 0, 632, 367, 367]),
];
/// The invariant 1 violation predicted after each step.
const DEFECTIVE_VIOLATIONS: [Option<(&str, &str)>; 6] = [
    Some(("1 alice: released <= vested", "released 1000 > vested 600")),
    Some(("1 alice: released <= vested", "released 1000 > vested 600")),
    Some(("1 bob: released <= vested", "released 632 > vested 499")),
    Some(("1 bob: released <= vested", "released 632 > vested 499")),
    None,
    None,
];

/// Differences between a recorded side and a table row, as text.
fn row_mismatches(at: &str, side: &Side, row: Row) -> Vec<String> {
    let [ar, ac, br, bc, locked] = row;
    let want = [
        ("vesting.alice.schedule", schedule(ALICE, ar)),
        ("vesting.alice.claimable", int(ac)),
        ("token.alice", int(ar)),
        ("vesting.bob.schedule", schedule(BOB, br)),
        ("vesting.bob.claimable", int(bc)),
        ("token.bob", int(br)),
        ("vesting.locked", int(locked)),
        ("token.contract", int(locked)),
        ("token.admin", int(3001)),
    ];
    let got = &side.observation.probes;
    want.into_iter()
        .filter(|(k, v)| got[*k] != ok(v))
        .map(|(k, v)| format!("{at}: {k}: expected {} got {}", ok(&v), got[k]))
        .collect()
}

fn mismatches(report: &[Checkpoint], pick: fn(&Checkpoint) -> &Side, steps: &[(Option<i128>, Row); 6]) -> Vec<String> {
    let mut out = vec![];
    for c in &report[..2] {
        out.extend(row_mismatches(&c.at, pick(c), BEFORE));
    }
    assert_eq!(report.len(), 8, "every step was replayed");
    for (c, (paid, row)) in report[2..].iter().zip(steps) {
        let result = &pick(c).call.as_ref().unwrap().result;
        println!("{} -> {result:?}", c.at);
        let matches = match paid {
            Some(n) => result == &Ok(format!("{:?}", int(*n))),
            None => result.is_err(),
        };
        if !matches {
            out.push(format!("{}: result: expected {paid:?} got {result:?}", c.at));
        }
        out.extend(row_mismatches(&c.at, pick(c), *row));
    }
    out
}

fn violated(c: &Checkpoint) -> Vec<(&str, &str)> {
    let all = c.candidate.invariants.iter();
    all.filter_map(|(n, i)| match i {
        Invariant::Violated(why) => Some((*n, why.as_str())),
        Invariant::Unavailable(why) => panic!("{}: {n}: {why}", c.at),
        _ => None,
    })
    .collect()
}

fn rules(a: &VestingCheckpointAdapter, report: &[Checkpoint]) -> Vec<Expected> {
    let version = report[1..].iter().map(|c| Expected {
        at: c.at.clone(),
        kind: Kind::Observable,
        what: "vesting.version".into(),
        control: "Ok(\"U32(1)\")".into(),
        candidate: "Ok(\"U32(2)\")".into(),
        count: 1,
        reason: "the new version reports 2".into(),
    });
    version.chain(last_claim_rules(a)).collect()
}

/// When P6_OUT is set, keep canonical and raw reports as files. Called before
/// any assertion, so a surprising result is preserved.
fn save(name: &str, report: &[Checkpoint], verdict: &Verdict) {
    println!("{name}: {:?}, incomplete {}", verdict.outcome, verdict.incomplete);
    for f in &verdict.findings {
        println!("  {} | {:?} | {:?} | {}\n      {}\n      {}", f.at, f.kind, f.status, f.what, f.control, f.candidate);
    }
    for r in &verdict.rejected_rules {
        println!("  rejected rule: {r}");
    }
    let Ok(dir) = std::env::var("P6_OUT") else { return };
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(format!("{dir}/{name}.canonical.txt"), canonical(report, verdict)).unwrap();
    std::fs::write(format!("{dir}/{name}.raw.txt"), raw(report)).unwrap();
}

#[test]
fn v1_matches_hand_calculation_and_declared_errors() {
    let a = adapter();
    let report = rehearse(&a, &a.current);
    let verdict = judge(&report, &[]);
    save("identity", &report, &verdict);
    assert_eq!(mismatches(&report, |c| &c.control, &SPEC), Vec::<String>::new());
    assert_eq!(verdict.outcome, Outcome::Pass);
}

/// The returned code is general, so check the host's own reason on V1.
#[test]
fn v1_s2_is_rejected_for_an_authorization_reason() {
    let a = adapter();
    let b = Branch::seeded(&a);
    assert!(common::auth_error(&b.env).is_none());
    let record = b.run_step(&Step::S2MalloryClaimsForAliceAt1600);
    let reason = common::auth_error(&b.env);
    println!("returned {:?}; host log: {reason:?}", record.result);
    assert_eq!(record.result, Err(AUTH_ERROR.into()));
    assert!(reason.is_some());
}

/// The text the LastClaim rules are built from is calibrated on an entry V1
/// itself wrote: Alice's schedule, created at 1000.
#[test]
fn v1_entry_text_matches_the_engine_recording() {
    let a = adapter();
    let b = Branch::seeded(&a);
    let (key, value) = entry_text(&b.fixture, "Schedule", &b.fixture.alice, schedule(ALICE, 400), sequence_at(1000));
    assert_eq!(b.observe().ledger.get(&key), Some(&value));
}

#[test]
fn challenge_compatible_passes() {
    let a = adapter();
    let report = rehearse(&a, &wasm("vesting_v2_compatible"));
    let verdict = judge(&report, &rules(&a, &report));
    save("compatible", &report, &verdict);
    assert_eq!(mismatches(&report, |c| &c.candidate, &SPEC), Vec::<String>::new());
    for c in &report {
        assert_eq!(violated(c), vec![], "{}", c.at);
    }
    assert_eq!(verdict.outcome, Outcome::Pass);
}

/// `last_claim` cannot be a shared probe (V1 has no such function), so it is
/// read directly from the upgraded branch.
#[test]
fn challenge_compatible_last_claim_view() {
    let a = adapter();
    let b = Branch::seeded(&a);
    b.upgrade(&wasm("vesting_v2_compatible")).result.unwrap();
    let read = || {
        [&b.fixture.alice, &b.fixture.bob]
            .map(|who| call(&b.env, &b.fixture.id, "last_claim", (who,).into_val(&b.env)).result)
    };
    let want = |x: u64, y: u64| [x, y].map(|n| Ok(format!("{:?}", ScVal::U64(n))));
    println!("after upgrade: {:?}", read());
    assert_eq!(read(), want(0, 0));
    let table = [(1600, 0), (1600, 0), (1600, 2500), (2500, 2500), (2500, 4000), (2500, 4000)];
    for (step, (x, y)) in a.scenario().iter().zip(table) {
        let _ = b.run_step(step);
        println!("{step:?}: {:?}", read());
        assert_eq!(read(), want(x, y), "{step:?}");
    }
}

#[test]
fn challenge_defective_blocks_for_the_stated_reason() {
    let a = adapter();
    let report = rehearse(&a, &wasm("vesting_v2_defective"));
    let verdict = judge(&report, &rules(&a, &report));
    save("defective", &report, &verdict);
    assert_eq!(mismatches(&report, |c| &c.candidate, &DEFECTIVE), Vec::<String>::new());
    for c in &report[..2] {
        assert_eq!(violated(c), vec![], "{}", c.at);
    }
    for (c, want) in report[2..].iter().zip(DEFECTIVE_VIOLATIONS) {
        assert_eq!(violated(c), Vec::from_iter(want), "{}", c.at);
    }
    assert_eq!(verdict.outcome, Outcome::Regression);
    // A correct block cites S1's payout, not only the version or the new key.
    assert!(verdict.findings.iter().any(|f| f.status == Status::Unexpected
        && f.at == "S1AliceClaimsAt1600"
        && f.what == "step result"
        && f.control == format!("{:?}", Ok::<_, String>(format!("{:?}", int(200))))
        && f.candidate == format!("{:?}", Ok::<_, String>(format!("{:?}", int(600))))));
}
