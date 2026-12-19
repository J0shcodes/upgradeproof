//! Turns recorded differences into a classified report and an outcome.
//! Every difference becomes a visible finding; nothing is filtered out.
use std::collections::{BTreeMap, BTreeSet};

use soroban_sdk::{
    testutils::{MockAuth, MockAuthInvoke},
    xdr::{ContractExecutable, LedgerEntryData, ScAddress, ScVal},
    Address, TryFromVal, Vec as SVec,
};

use crate::{quiet_env, Checkpoint, EntryClass, Invariant, Side};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The target now runs the supplied WASM.
    Executable,
    /// Entries created by the SDK's mocked accounts, not by any contract.
    TestTool,
    /// Used-authorization entries.
    Nonce,
    Storage,
    /// The upgrade call failed, so there is no candidate to judge.
    Upgrade,
    Observable,
    Event,
    Execution,
    /// A recorded requirement was removed, changed or reordered. Never excusable.
    Auth,
    /// Only whole new requirements appeared. Blocks unless an exact rule matches.
    AuthAdded,
    /// The candidate's migration call failed, so there is nothing to replay.
    Migration,
    Invariant,
    /// Something that should have been checked could not be.
    Coverage,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// Explained by the upgrade or the test tool itself, with the reason.
    Metadata(String),
    /// Matched by a developer rule, with the developer's reason.
    Expected(String),
    Unexpected,
    Incomplete,
}

#[derive(Clone, Debug)]
pub struct Finding {
    pub at: String,
    pub kind: Kind,
    pub what: String,
    pub control: String,
    pub candidate: String,
    pub status: Status,
}

/// An expected change. Every field must match exactly; there are no wildcards.
#[derive(Clone, Debug)]
pub struct Expected {
    pub at: String,
    pub kind: Kind,
    pub what: String,
    pub control: String,
    pub candidate: String,
    pub count: usize,
    pub reason: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Pass = 0,
    Regression = 1,
    Incomplete = 2,
}

#[derive(Debug)]
pub struct Verdict {
    pub outcome: Outcome,
    /// Some required evidence is missing. Set alongside a regression too.
    pub incomplete: bool,
    pub findings: Vec<Finding>,
    /// Rules that matched nothing, matched the wrong number of times, or
    /// tried to excuse something that cannot be excused.
    pub rejected_rules: Vec<String>,
}

/// Kinds no rule may excuse.
const NEVER_EXCUSABLE: [Kind; 6] =
    [Kind::Invariant, Kind::Coverage, Kind::Upgrade, Kind::Migration, Kind::Auth, Kind::Executable];

/// The single place where a run is decided. Precedence: any unexpected
/// finding or rejected rule gives Regression; otherwise any missing evidence
/// gives Incomplete; only then Pass.
pub fn judge(report: &[Checkpoint], rules: &[Expected]) -> Verdict {
    let mut findings = vec![];
    // Approvals used by the upgrade and migration calls, and the nonce excess
    // they leave behind, as of the latest such checkpoint.
    let (mut approvals, mut baseline, mut migrated) = (0, BTreeMap::new(), false);
    for c in report {
        migrated |= c.at == "after migration";
        if is_setup(c) {
            if let Some(call) = &c.candidate.call {
                approvals += call.auths.iter().filter(|l| l.ends_with(" authorizes")).count();
            }
            baseline = nonce_excess(c);
        }
        classify_ledger(c, &baseline, approvals, migrated, &mut findings);
        let mut add = |kind, list: &[(String, String, String)]| {
            for (what, l, r) in list {
                findings.push(finding(c, kind, what, l, r, Status::Unexpected));
            }
        };
        add(Kind::Observable, &c.observable);
        add(Kind::Event, &c.events);
        add(Kind::Execution, &c.execution);
        for (what, l, r) in &c.auth {
            let kind = if what == "auth added" { Kind::AuthAdded } else { Kind::Auth };
            findings.push(finding(c, kind, what, l, r, Status::Unexpected));
        }
        if let Some(error) = &c.upgrade_error {
            let status = Status::Unexpected;
            findings.push(finding(c, Kind::Upgrade, "upgrade call", "", error, status));
        }
        if let Some(error) = &c.migration_error {
            let status = Status::Unexpected;
            findings.push(finding(c, Kind::Migration, "migration call", "", error, status));
        }
        installed_executable(c, &mut findings);
        step_outcomes(c, &mut findings);
        for (side, label) in [(&c.control, "control"), (&c.candidate, "candidate")] {
            for name in &side.observation.unreadable {
                let (what, why) = (format!("{label}: probe {name}"), &side.observation.probes[name]);
                findings.push(finding(c, Kind::Coverage, &what, "", why, Status::Incomplete));
            }
            invariants(c, side, label, &mut findings);
        }
    }

    coverage(report, &mut findings);

    let mut rejected_rules = vec![];
    let key = |r: &Expected| (r.at.clone(), r.kind, r.what.clone(), r.control.clone(), r.candidate.clone());
    for (i, rule) in rules.iter().enumerate() {
        let label = format!("{} / {:?} / {}", rule.at, rule.kind, rule.what);
        let malformed = if rule.reason.trim().is_empty() {
            Some("no reason given")
        } else if rule.at.is_empty() || rule.what.is_empty() {
            Some("empty checkpoint or subject")
        } else if rule.count == 0 {
            Some("count must be at least 1")
        } else if rules[..i].iter().any(|earlier| key(earlier) == key(rule)) {
            Some("duplicate of an earlier rule")
        } else {
            None
        };
        if let Some(why) = malformed {
            rejected_rules.push(format!("{label}: malformed rule: {why}"));
            continue;
        }
        let matches: Vec<usize> = findings
            .iter()
            .enumerate()
            .filter(|(_, f)| f.status == Status::Unexpected || f.status == Status::Incomplete)
            .filter(|(_, f)| {
                (&f.at, f.kind, &f.what, &f.control, &f.candidate)
                    == (&rule.at, rule.kind, &rule.what, &rule.control, &rule.candidate)
            })
            .map(|(i, _)| i)
            .collect();
        if NEVER_EXCUSABLE.contains(&rule.kind) {
            rejected_rules.push(format!("{label}: this kind can never be excused"));
        } else if matches.len() != rule.count {
            let found = matches.len();
            rejected_rules.push(format!("{label}: expected {} match(es), found {found}", rule.count));
        } else {
            for i in matches {
                findings[i].status = Status::Expected(rule.reason.clone());
            }
        }
    }

    let any = |s: Status| findings.iter().any(|f| f.status == s);
    let incomplete = any(Status::Incomplete) || report.len() < 2;
    let outcome = if any(Status::Unexpected) || !rejected_rules.is_empty() {
        Outcome::Regression
    } else if incomplete {
        Outcome::Incomplete
    } else {
        Outcome::Pass
    };
    Verdict { outcome, incomplete, findings, rejected_rules }
}

/// The upgrade and migration checkpoints, where the candidate alone acts.
fn is_setup(c: &Checkpoint) -> bool {
    c.at == "after upgrade" || c.at == "after migration"
}

/// Whether the candidate branch really runs the supplied candidate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Installed {
    /// Before the upgrade, or the upgrade call failed (reported separately).
    NotDue,
    Verified,
    /// The target runs other code; holds the hash found.
    Mismatch(String),
    /// The target's code could not be read from the ledger.
    Unavailable,
}

/// Compares the code hash read from the target's ledger entry with the hash of
/// the candidate file. A successful upgrade call alone proves nothing.
pub fn installed(c: &Checkpoint) -> Installed {
    if c.at == "before upgrade" || c.upgrade_error.is_some() {
        return Installed::NotDue;
    }
    let found = c.candidate.observation.classes.values().find_map(|class| match class {
        EntryClass::Instance { contract, code, .. } if *contract == c.target => Some(code),
        _ => None,
    });
    match found {
        None => Installed::Unavailable,
        Some(code) if *code == c.artifact => Installed::Verified,
        Some(code) => Installed::Mismatch(code.clone()),
    }
}

/// Checked at every checkpoint after the upgrade: once the target runs other
/// code, nothing later says anything about the candidate. Never excusable.
fn installed_executable(c: &Checkpoint, out: &mut Vec<Finding>) {
    let (kind, what, found, status) = match installed(c) {
        Installed::NotDue | Installed::Verified => return,
        Installed::Mismatch(code) => {
            (Kind::Executable, "target does not run the supplied candidate", code, Status::Unexpected)
        }
        Installed::Unavailable => {
            let why = "no readable contract instance for the target".to_string();
            (Kind::Coverage, "target executable could not be verified", why, Status::Incomplete)
        }
    };
    let want = format!("supplied candidate: {}", c.artifact);
    out.push(finding(c, kind, what, &want, &found, status));
}

/// Declared outcomes, and steps whose auth and events could not be compared.
fn step_outcomes(c: &Checkpoint, out: &mut Vec<Finding>) {
    let (Some(l), Some(r)) = (&c.control.call, &c.candidate.call) else { return };
    let gap = |what: &str, why: String| finding(c, Kind::Coverage, what, "", &why, Status::Incomplete);
    if let Some(expected) = &c.expected {
        // If the control misses the declaration, the scenario is wrong, so the
        // candidate cannot be judged against it. Any difference between the
        // branches is still reported as a step result difference.
        if !expected.met_by(&l.result) {
            let why = format!("declared {expected:?}, control gave {:?}", l.result);
            out.push(gap("control: step did not behave as declared", why));
        } else if !expected.met_by(&r.result) {
            let (want, got) = (format!("{expected:?}"), format!("{:?}", r.result));
            let status = Status::Unexpected;
            out.push(finding(c, Kind::Execution, "candidate: declared outcome not met", &want, &got, status));
        }
    }
    match (l.result.is_ok(), r.result.is_ok()) {
        (false, false) if c.expected.is_none() => out.push(gap(
            "step failed in both branches without a declared failure",
            "auth and events were not recorded".into(),
        )),
        (true, false) | (false, true) => out.push(gap(
            "auth and events not comparable",
            "the step failed in one branch only".into(),
        )),
        _ => {}
    }
}

/// A run that checks nothing must not pass.
fn coverage(report: &[Checkpoint], out: &mut Vec<Finding>) {
    if report.iter().any(|c| c.upgrade_error.is_some() || c.migration_error.is_some()) {
        return; // already a regression; nothing after it was run
    }
    let gap = |c: &Checkpoint, what: &str| finding(c, Kind::Coverage, what, "", "", Status::Incomplete);
    let evaluated = |c: &Checkpoint| {
        let side = &c.candidate.invariants;
        side.iter().any(|(_, i)| !matches!(i, Invariant::NotApplicable))
    };
    let Some(setup) = report.iter().filter(|c| is_setup(c)).last() else { return };
    let steps: Vec<_> = report.iter().filter(|c| c.at != "before upgrade" && !is_setup(c)).collect();
    if steps.is_empty() {
        out.push(gap(setup, "scenario has no steps"));
    }
    for c in report.iter().filter(|c| is_setup(c)) {
        if !evaluated(c) {
            out.push(gap(c, "no invariant evaluated after the upgrade"));
        }
    }
    if let Some(last) = steps.last() {
        if !evaluated(last) {
            out.push(gap(last, "no invariant evaluated after the scenario"));
        }
    }
    invariant_completeness(report, out);
    for c in report {
        if c.control.observation.probes.is_empty() || c.candidate.observation.probes.is_empty() {
            out.push(gap(c, "no probes recorded"));
        }
    }
}

/// Every invariant seen in either branch at any checkpoint is required at all
/// of them, under the same name. An adapter that means "not here" must say so
/// with `NotApplicable`, and both branches must then agree.
fn invariant_completeness(report: &[Checkpoint], out: &mut Vec<Finding>) {
    let sides = |c: &'_ Checkpoint| [("control", c.control.invariants.clone()), ("candidate", c.candidate.invariants.clone())];
    let required: BTreeSet<&'static str> =
        report.iter().flat_map(sides).flat_map(|(_, list)| list).map(|(name, _)| name).collect();
    for name in required {
        let mut gap = |c: &Checkpoint, what: String, why: &str| {
            out.push(finding(c, Kind::Coverage, &what, "", why, Status::Incomplete))
        };
        let mut evaluated_after = false;
        for c in report {
            // Per branch: Some(true) evaluated, Some(false) declared not applicable.
            let applies = sides(c).map(|(label, list)| {
                let found: Vec<_> = list.iter().filter(|(n, _)| *n == name).collect();
                match found[..] {
                    [(_, i)] => return Some(!matches!(i, Invariant::NotApplicable)),
                    [] => gap(c, format!("{label}: required invariant missing: {name}"), "not reported at this checkpoint"),
                    _ => gap(c, format!("{label}: invariant name not unique: {name}"), "reported more than once at this checkpoint"),
                }
                None
            });
            if let [Some(control), Some(candidate)] = applies {
                if control != candidate {
                    let branch = if control { "control" } else { "candidate" };
                    gap(c, format!("invariant evaluated in one branch only: {name}"), &format!("evaluated in the {branch} only"));
                }
            }
            evaluated_after |= c.at != "before upgrade" && applies[1] == Some(true);
        }
        if !evaluated_after {
            let last = report.last().expect("there is an upgrade checkpoint");
            gap(last, format!("required invariant never evaluated after the upgrade: {name}"), "");
        }
    }
}

fn finding(c: &Checkpoint, kind: Kind, what: &str, l: &str, r: &str, status: Status) -> Finding {
    Finding {
        at: c.at.clone(),
        kind,
        what: what.into(),
        control: l.into(),
        candidate: r.into(),
        status,
    }
}

fn invariants(c: &Checkpoint, side: &Side, label: &str, out: &mut Vec<Finding>) {
    for (name, result) in &side.invariants {
        let what = format!("{label}: {name}");
        let (kind, status, text) = match result {
            Invariant::Held | Invariant::NotApplicable => continue,
            // A control that breaks its own rules makes the comparison moot.
            Invariant::Violated(why) if label == "control" => {
                (Kind::Coverage, Status::Incomplete, why)
            }
            Invariant::Violated(why) => (Kind::Invariant, Status::Unexpected, why),
            Invariant::Unavailable(why) => (Kind::Coverage, Status::Incomplete, why),
        };
        out.push(finding(c, kind, &what, "", text, status));
    }
}

/// Assigns every raw ledger difference to a finding.
fn classify_ledger(
    c: &Checkpoint,
    baseline: &BTreeMap<String, i64>,
    approvals: usize,
    migrated: bool,
    out: &mut Vec<Finding>,
) {
    let class = |side: &Side, key: &str| side.observation.classes.get(key).cloned();
    // Code hashes belonging to mocked accounts that exist only in the candidate.
    let mut tool_code = BTreeSet::new();
    for (key, _, _) in &c.raw_ledger {
        if let (None, Some(EntryClass::Instance { contract, code, .. })) =
            (class(&c.control, key), class(&c.candidate, key))
        {
            if mocked_account_code(&contract).as_ref() == Some(&code) {
                tool_code.insert(code);
            }
        }
    }
    let mut nonces = 0;
    for (key, l, r) in &c.raw_ledger {
        let (old, new) = (class(&c.control, key), class(&c.candidate, key));
        let (kind, status, l, r) = match (&old, &new) {
            (None | Some(EntryClass::Nonce { .. }), None | Some(EntryClass::Nonce { .. })) => {
                nonces += 1;
                continue;
            }
            (None, Some(EntryClass::Code { hash })) if *hash == c.artifact => {
                (Kind::Executable, Status::Metadata("the supplied WASM was uploaded".into()), l, r)
            }
            (None, Some(EntryClass::Code { hash })) if tool_code.contains(hash) => {
                (Kind::TestTool, Status::Metadata("code of a mocked test account".into()), l, r)
            }
            (None, Some(EntryClass::Instance { code, .. })) if tool_code.contains(code) => {
                (Kind::TestTool, Status::Metadata("mocked test account".into()), l, r)
            }
            (
                Some(EntryClass::Instance { contract, code: old_code, rest: old_rest }),
                Some(EntryClass::Instance { code: new_code, rest: new_rest, .. }),
            ) if *contract == c.target => {
                if old_code != new_code {
                    let status = if *new_code == c.artifact {
                        Status::Metadata("the target runs the supplied WASM".into())
                    } else {
                        Status::Unexpected
                    };
                    let what = "target executable";
                    out.push(finding(c, Kind::Executable, what, old_code, new_code, status));
                }
                if old_rest == new_rest {
                    continue;
                }
                (Kind::Storage, Status::Unexpected, old_rest, new_rest)
            }
            _ => (Kind::Storage, Status::Unexpected, l, r),
        };
        out.push(finding(c, kind, key, l, r, status));
    }

    // Nonces are numbered per environment, so one extra approval renumbers all
    // later ones. Compare how many each account used, with expiry, instead.
    let excess = nonce_excess(c);
    if nonces == 0 && excess.is_empty() {
        return;
    }
    let explained = excess == *baseline
        && baseline.values().all(|n| *n > 0)
        && baseline.values().sum::<i64>() == approvals as i64;
    let status = if explained {
        let why = format!("{approvals} approval used by the upgrade itself; later ones renumbered");
        let why = if migrated { why.replace("by the upgrade itself", "by the upgrade and migration") } else { why };
        Status::Metadata(why)
    } else {
        Status::Unexpected
    };
    let what = format!("used authorizations ({nonces} raw entries)");
    let text = format!("extra per account and expiry: {excess:?}");
    out.push(finding(c, Kind::Nonce, &what, "", &text, status));
}

/// Candidate minus control: used authorizations per account and expiry ledger.
fn nonce_excess(c: &Checkpoint) -> BTreeMap<String, i64> {
    let mut count = BTreeMap::new();
    for (side, sign) in [(&c.control, -1), (&c.candidate, 1)] {
        for class in side.observation.classes.values() {
            if let EntryClass::Nonce { account, live_until } = class {
                *count.entry(format!("{account:?} until {live_until:?}")).or_insert(0) += sign;
            }
        }
    }
    count.retain(|_, n| *n != 0);
    count
}

/// The exact code hash the SDK gives a mocked account at this address, worked
/// out in a scratch environment rather than assumed.
fn mocked_account_code(account: &ScAddress) -> Option<String> {
    let env = quiet_env();
    let address = Address::try_from_val(&env, account).ok()?;
    env.mock_auths(&[MockAuth {
        address: &address,
        invoke: &MockAuthInvoke {
            contract: &address,
            fn_name: "unused",
            args: SVec::new(&env),
            sub_invokes: &[],
        },
    }]);
    env.to_ledger_snapshot().ledger_entries.iter().find_map(|(_, (entry, _))| match &entry.data {
        LedgerEntryData::ContractData(d) if d.contract == *account => match &d.val {
            ScVal::ContractInstance(i) => match &i.executable {
                ContractExecutable::Wasm(hash) => Some(format!("{hash:?}")),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    })
}

/// Everything that must be identical between repeated runs. Contains no clock
/// times, durations or paths; those belong in separate run metadata.
pub fn canonical(report: &[Checkpoint], verdict: &Verdict) -> String {
    let mut out = format!("outcome: {:?} ({})\n", verdict.outcome, verdict.outcome as i32);
    if verdict.incomplete && verdict.outcome != Outcome::Incomplete {
        out += "incomplete evidence: yes\n";
    }
    for rule in &verdict.rejected_rules {
        out += &format!("rejected rule: {rule}\n");
    }
    for c in report {
        out += &format!("\n== {}\n", c.at);
        for (label, side) in [("control", &c.control), ("candidate", &c.candidate)] {
            if let Some(call) = &side.call {
                out += &format!("{label} result: {:?}\n", call.result);
                for line in &call.auths {
                    out += &format!("{label} auth: {line}\n");
                }
                for event in &call.events {
                    out += &format!("{label} event: {event}\n");
                }
            }
            for (name, value) in &side.observation.probes {
                out += &format!("{label} probe: {name} = {value}\n");
            }
            for (name, result) in &side.invariants {
                out += &format!("{label} invariant: {name} = {result:?}\n");
            }
        }
        for reason in &c.not_compared {
            out += &format!("not compared: {reason}\n");
        }
        for f in verdict.findings.iter().filter(|f| f.at == c.at) {
            out += &format!("finding [{:?}] {:?}: {}\n", f.status, f.kind, f.what);
            out += &format!("  control:   {}\n  candidate: {}\n", f.control, f.candidate);
        }
    }
    out
}

/// Unclassified recordings, including the full ledger of both branches.
pub fn raw(report: &[Checkpoint]) -> String {
    format!("{report:#?}\n")
}
