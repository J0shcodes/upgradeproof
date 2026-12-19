//! Spike-level rehearsal core. Knows nothing about any particular contract:
//! everything contract-specific sits behind `ScenarioAdapter`.
pub mod verdict;

use std::collections::BTreeMap;

use soroban_sdk::{
    testutils::{
        AuthorizedFunction, AuthorizedInvocation, EnvTestConfig, Events as _, Logs as _,
    },
    xdr::{
        ContractEvent, ContractEventBody, ContractExecutable, LedgerEntryData, ScAddress, ScVal,
    },
    Address, BytesN, Env, Error, Symbol, TryFromVal, Val, Vec as SVec,
};

/// What a contract team would write for their own contract.
pub trait ScenarioAdapter {
    type Fixture;
    type Step: std::fmt::Debug;

    /// The environment a branch starts in. Override to start from imported
    /// ledger state. Every call must give an independent, identical copy.
    fn environment(&self) -> Env {
        quiet_env()
    }
    /// Deploy the current version and create its pre-upgrade state.
    fn seed(&self, env: &Env) -> Self::Fixture;
    fn target(&self, fixture: &Self::Fixture) -> Address;
    /// Upgrade through the contract's own entrypoint, with real authorization.
    fn upgrade(&self, env: &Env, fixture: &Self::Fixture, wasm: &BytesN<32>) -> CallRecord;
    fn scenario(&self) -> Vec<Self::Step>;
    fn run_step(&self, env: &Env, fixture: &Self::Fixture, step: &Self::Step) -> CallRecord;
    /// Named semantic reads, e.g. balances. A read that fails must be `Err`.
    fn observe(&self, env: &Env, fixture: &Self::Fixture) -> Probes;
    /// Developer-defined rules. `pre_upgrade` holds the probes from before the
    /// upgrade, and is given only at the checkpoints straight after the upgrade
    /// and after any migration.
    fn invariants(
        &self,
        env: &Env,
        fixture: &Self::Fixture,
        pre_upgrade: Option<&BTreeMap<String, String>>,
    ) -> Vec<(&'static str, Invariant)>;
    /// The declared outcome of a step. `None` means undeclared: then a step
    /// that fails in both branches leaves the run incomplete.
    fn expect(&self, _step: &Self::Step) -> Option<Expect> {
        None
    }
    /// A migration the candidate needs straight after its upgrade, run in the
    /// candidate only. `None`: the candidate needs no migration.
    fn migrate(&self, _env: &Env, _fixture: &Self::Fixture) -> Option<CallRecord> {
        None
    }
}

/// What a scenario step is declared to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Expect {
    Succeeds,
    /// Fails with exactly this recorded error text.
    FailsWith(String),
}

impl Expect {
    pub fn met_by(&self, result: &Result<String, String>) -> bool {
        match self {
            Expect::Succeeds => result.is_ok(),
            Expect::FailsWith(error) => result.as_ref().err() == Some(error),
        }
    }
}

pub type Probes = BTreeMap<String, Result<String, String>>;

#[derive(Clone, Debug, PartialEq)]
pub enum Invariant {
    Held,
    Violated(String),
    /// Could not be evaluated. Never counts as held.
    Unavailable(String),
    NotApplicable,
}

type Diff = Vec<(String, String, String)>;

/// Differences at one checkpoint, as (what, control, candidate). The kinds
/// stay separate: a regression may show in some and not in others.
#[derive(Debug)]
pub struct Checkpoint {
    pub at: String,
    pub raw_ledger: Diff,
    pub observable: Diff,
    /// One entry per added or missing event, plus one if the order changed.
    pub events: Diff,
    /// Set if the upgrade call itself failed; nothing is replayed after that.
    pub upgrade_error: Option<String>,
    /// Set if the migration call failed; nothing is replayed after that.
    pub migration_error: Option<String>,
    /// The step's declared outcome, if any.
    pub expected: Option<Expect>,
    /// Steps the control completed and the candidate rejected, or vice versa.
    pub execution: Diff,
    /// Recorded authorization requirements. Not proof of enforcement.
    /// "auth added" when only whole new signer trees appear; otherwise
    /// "required auth" (something was removed, changed or reordered).
    pub auth: Diff,
    /// Comparisons that could not be made, and why. Never treated as equal.
    pub not_compared: Vec<String>,
    /// Candidate invariants that did not hold.
    pub invariants: Vec<(&'static str, Invariant)>,
    /// Full recordings behind the differences above.
    pub control: Side,
    pub candidate: Side,
    /// The contract under test, and the hash of the WASM supplied for it.
    pub target: ScAddress,
    pub artifact: String,
}

/// Everything recorded in one branch at one checkpoint.
#[derive(Clone, Debug, PartialEq)]
pub struct Side {
    pub observation: Observation,
    pub call: Option<CallRecord>,
    pub invariants: Vec<(&'static str, Invariant)>,
}

/// One isolated environment plus the fixture living in it.
pub struct Branch<'a, A: ScenarioAdapter> {
    pub adapter: &'a A,
    pub env: Env,
    pub fixture: A::Fixture,
}

/// Everything recorded immediately after one invocation.
#[derive(Clone, Debug, PartialEq)]
pub struct CallRecord {
    pub result: Result<String, String>,
    /// Recorded requirements, one line per call, indented by nesting depth.
    pub auths: Vec<String>,
    /// In emission order.
    pub events: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Observation {
    pub probes: BTreeMap<String, String>,
    /// Probes that failed. Failing alike in both branches is not agreement.
    pub unreadable: Vec<String>,
    /// Every ledger entry in the environment, unfiltered: key -> value and TTL.
    pub ledger: BTreeMap<String, String>,
    /// What each of those entries is, for classification.
    pub classes: BTreeMap<String, EntryClass>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum EntryClass {
    /// `rest` is the instance storage and TTL, without the executable.
    Instance { contract: ScAddress, code: String, rest: String },
    Code { hash: String },
    /// Replay protection for one used authorization.
    Nonce { account: ScAddress, live_until: Option<u32> },
    Data,
}

impl<'a, A: ScenarioAdapter> Branch<'a, A> {
    pub fn seeded(adapter: &'a A) -> Self {
        let env = adapter.environment();
        let fixture = adapter.seed(&env);
        Branch { adapter, env, fixture }
    }

    /// Upload `wasm`, then ask the contract to upgrade itself to it.
    pub fn upgrade(&self, wasm: &[u8]) -> CallRecord {
        let hash = self.env.deployer().upload_contract_wasm(wasm);
        self.adapter.upgrade(&self.env, &self.fixture, &hash)
    }

    pub fn run_step(&self, step: &A::Step) -> CallRecord {
        self.adapter.run_step(&self.env, &self.fixture, step)
    }

    /// WASM hash the target contract instance points at, read from the ledger.
    pub fn executable(&self) -> String {
        let target = self.adapter.target(&self.fixture);
        format!("{:?}", target.executable())
    }

    pub fn observe(&self) -> Observation {
        // Ledger first, so that probe calls cannot influence it.
        let (mut ledger, mut classes) = (BTreeMap::new(), BTreeMap::new());
        for (key, (entry, live_until)) in self.env.to_ledger_snapshot().ledger_entries {
            let (value, class) = match &entry.data {
                LedgerEntryData::ContractCode(c) => {
                    let hash = format!("{:?}", c.hash);
                    (format!("code {} bytes", c.code.len()), EntryClass::Code { hash })
                }
                LedgerEntryData::ContractData(d) => {
                    let contract = d.contract.clone();
                    let class = match (&d.key, &d.val) {
                        (ScVal::LedgerKeyNonce(_), _) => {
                            EntryClass::Nonce { account: contract, live_until }
                        }
                        (_, ScVal::ContractInstance(i)) => EntryClass::Instance {
                            contract,
                            code: match &i.executable {
                                ContractExecutable::Wasm(hash) => format!("{hash:?}"),
                                other => format!("{other:?}"),
                            },
                            rest: format!("{:?} live_until={live_until:?}", i.storage),
                        },
                        _ => EntryClass::Data,
                    };
                    (format!("{:?}", entry.data), class)
                }
                other => (format!("{other:?}"), EntryClass::Data),
            };
            let key = format!("{key:?}");
            ledger.insert(key.clone(), format!("{value} live_until={live_until:?}"));
            classes.insert(key, class);
        }
        let probes = self.adapter.observe(&self.env, &self.fixture);
        let failed = probes.iter().filter(|(_, v)| v.is_err());
        Observation {
            unreadable: failed.map(|(name, _)| name.clone()).collect(),
            probes: probes.into_iter().map(|(k, v)| (k, v.unwrap_or_else(|e| e))).collect(),
            ledger,
            classes,
        }
    }
}

/// Seed two branches, upgrade one, replay the scenario in both, and report the
/// differences at every checkpoint. Judges nothing and knows no contract.
/// If the upgrade call fails, the report ends there with `upgrade_error` set.
pub fn rehearse<A: ScenarioAdapter>(adapter: &A, candidate_wasm: &[u8]) -> Vec<Checkpoint> {
    let control = Branch::seeded(adapter);
    let candidate = Branch::seeded(adapter);
    let before = candidate.observe();
    assert_eq!(control.observe(), before, "branches must start equivalent");
    let target = ScAddress::from(&adapter.target(&candidate.fixture));
    let hash = quiet_env().deployer().upload_contract_wasm(candidate_wasm);
    let artifact = format!("{:?}", soroban_sdk::xdr::Hash(hash.to_array()));

    let side = |b: &Branch<A>, pre: Option<&_>, call: Option<CallRecord>| Side {
        observation: b.observe(),
        call,
        invariants: adapter.invariants(&b.env, &b.fixture, pre),
    };
    let checkpoint = |at: String, pre: Option<&_>, calls: (Option<_>, Option<_>), expected| {
        let (control, candidate) = (side(&control, pre, calls.0), side(&candidate, pre, calls.1));
        let mut c = Checkpoint {
            at,
            raw_ledger: diff(&control.observation.ledger, &candidate.observation.ledger),
            observable: diff(&control.observation.probes, &candidate.observation.probes),
            events: vec![],
            upgrade_error: None,
            migration_error: None,
            expected,
            execution: vec![],
            auth: vec![],
            not_compared: vec![],
            invariants: candidate.invariants.clone(),
            control,
            candidate,
            target: target.clone(),
            artifact: artifact.clone(),
        };
        c.invariants.retain(|(_, i)| !matches!(i, Invariant::Held | Invariant::NotApplicable));
        if let (Some(l), Some(r)) = (&c.control.call, &c.candidate.call) {
            let both_ok = l.result.is_ok() && r.result.is_ok();
            if l.result != r.result {
                let list = if both_ok { &mut c.observable } else { &mut c.execution };
                let show = |x: &CallRecord| format!("{:?}", x.result);
                list.push(("step result".into(), show(l), show(r)));
            }
            // A failed call is rolled back and records neither auth nor events,
            // so a difference there would only repeat the failure.
            if !both_ok {
                c.not_compared.push("auth and events: the step failed in at least one branch".into());
            } else {
                c.auth.extend(classify_auth(&l.auths, &r.auths));
                c.events = event_diff(&l.events, &r.events);
            }
        }
        c
    };

    let mut report = vec![checkpoint("before upgrade".into(), None, (None, None), None)];
    let upgrade = candidate.upgrade(candidate_wasm);
    let failure = upgrade.result.clone().err();
    let pre = Some(&before.probes);
    let mut after = checkpoint("after upgrade".into(), pre, (None, Some(upgrade)), None);
    if failure.is_some() {
        after.upgrade_error = failure;
        report.push(after);
        return report;
    }
    report.push(after);
    if let Some(migration) = adapter.migrate(&candidate.env, &candidate.fixture) {
        let failure = migration.result.clone().err();
        let mut after = checkpoint("after migration".into(), pre, (None, Some(migration)), None);
        after.migration_error = failure.clone();
        report.push(after);
        if failure.is_some() {
            return report;
        }
    }
    for step in adapter.scenario() {
        let calls = (Some(control.run_step(&step)), Some(candidate.run_step(&step)));
        let expected = adapter.expect(&step);
        report.push(checkpoint(format!("{step:?}"), None, calls, expected));
    }
    report
}

/// An environment that does not write snapshot files when dropped.
pub(crate) fn quiet_env() -> Env {
    Env::new_with_config(EnvTestConfig {
        capture_snapshot_at_drop: false,
    })
}

/// Split recorded requirements into whole signer trees: a top-level
/// "... authorizes" line and every indented line below it.
fn auth_blocks(lines: &[String]) -> Vec<String> {
    let mut blocks: Vec<String> = vec![];
    for line in lines {
        match blocks.last_mut() {
            Some(block) if line.starts_with(' ') => {
                block.push('\n');
                block.push_str(line);
            }
            _ => blocks.push(line.clone()),
        }
    }
    blocks
}

/// Classify a difference in recorded requirements, conservatively.
/// Only whole new signer trees, with every control tree still present
/// unchanged and in the same order, count as "auth added". Anything else
/// (a removal, a different signer, arguments or nesting, a reordering) is
/// "required auth", which can never be excused.
pub fn classify_auth(control: &[String], candidate: &[String]) -> Option<(String, String, String)> {
    if control == candidate {
        return None;
    }
    let (old, new) = (auth_blocks(control), auth_blocks(candidate));
    let mut rest = new.iter();
    let kept_in_order = old.iter().all(|b| rest.any(|n| n == b));
    if kept_in_order && new.len() > old.len() {
        let added: Vec<_> = {
            let mut remaining = old.clone();
            new.iter()
                .filter(|b| match remaining.iter().position(|o| o == *b) {
                    Some(i) => {
                        remaining.remove(i);
                        false
                    }
                    None => true,
                })
                .cloned()
                .collect()
        };
        return Some(("auth added".into(), "<absent>".into(), added.join("\n")));
    }
    Some(("required auth".into(), control.join("\n"), candidate.join("\n")))
}

/// Event-by-event comparison, so one new event is one difference.
fn event_diff(control: &[String], candidate: &[String]) -> Diff {
    let without = |from: &[String], remove: &[String]| {
        let mut left = from.to_vec();
        for event in remove {
            if let Some(i) = left.iter().position(|e| e == event) {
                left.remove(i);
            }
        }
        left
    };
    let (missing, added) = (without(control, candidate), without(candidate, control));
    let (c, n) = (without(control, &missing), without(candidate, &added));
    let absent = || "<absent>".to_string();
    let mut out: Diff = vec![];
    out.extend(missing.into_iter().map(|e| ("event missing".into(), e, absent())));
    out.extend(added.into_iter().map(|e| ("event added".into(), absent(), e)));
    if c != n {
        out.push(("event order".into(), c.join("\n"), n.join("\n")));
    }
    out
}

pub fn event_text(event: &ContractEvent) -> String {
    let ContractEventBody::V0(body) = &event.body;
    format!("{:?} topics={:?} data={:?}", event.contract_id, body.topics, body.data)
}

/// Invoke a contract and record the outcome before anything else can run.
pub fn call(env: &Env, contract: &Address, function: &str, args: SVec<Val>) -> CallRecord {
    let outcome =
        env.try_invoke_contract::<Val, Error>(contract, &Symbol::new(env, function), args);
    let mut auths = vec![];
    for (who, invocation) in env.auths() {
        auths.push(format!("{who:?} authorizes"));
        flatten(env, &invocation, 1, &mut auths);
    }
    let events = env.events().all().events().iter().map(event_text).collect();
    let result = match outcome {
        Ok(Ok(value)) => Ok(format!("{:?}", ScVal::try_from_val(env, &value).unwrap())),
        Ok(Err(error)) => Err(format!("conversion: {error:?}")),
        Err(Ok(error)) => Err(format!("{error:?}")),
        Err(Err(abort)) => Err(format!("{abort:?}")),
    };
    CallRecord { result, auths, events }
}

/// Decode values to XDR. Plain Debug output would show host object handles
/// (`obj#761`), which vary between environments and hide the real arguments.
fn flatten(env: &Env, node: &AuthorizedInvocation, depth: usize, out: &mut Vec<String>) {
    let line = match &node.function {
        AuthorizedFunction::Contract((contract, function, args)) => {
            let args: Vec<_> = args
                .iter()
                .map(|v| format!("{:?}", ScVal::try_from_val(env, &v).unwrap()))
                .collect();
            format!("{contract:?}.{function:?}({})", args.join(", "))
        }
        other => format!("{other:?}"),
    };
    out.push(format!("{}{line}", "  ".repeat(depth)));
    for sub in &node.sub_invocations {
        flatten(env, sub, depth + 1, out);
    }
}

/// Host diagnostic messages for the most recent activity.
pub fn diagnostics(env: &Env) -> Vec<String> {
    env.logs().all()
}

/// Keys whose values differ, as (key, left, right). Missing values are explicit.
pub fn diff(
    left: &BTreeMap<String, String>,
    right: &BTreeMap<String, String>,
) -> Vec<(String, String, String)> {
    let get = |m: &BTreeMap<String, String>, k| m.get(k).cloned().unwrap_or("<absent>".into());
    let keys: std::collections::BTreeSet<_> = left.keys().chain(right.keys()).collect();
    keys.into_iter()
        .map(|k| (k.clone(), get(left, k), get(right, k)))
        .filter(|(_, l, r)| l != r)
        .collect()
}
