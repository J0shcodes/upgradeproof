//! Report building. Everything here is deterministic: no clock times,
//! durations or paths. Those go in `metadata.json`, written separately.
use std::collections::{BTreeMap, BTreeSet};

use harness::{
    verdict::{installed, Finding, Installed, Kind, Outcome as Result_, Status, Verdict},
    Invariant,
};
use serde_json::{json, Value};

use crate::registry::{Candidate, Outcome, Scenario};

/// 1.1 adds `coverage.skipped` and, per checkpoint, `candidate_installed`.
pub const SCHEMA_VERSION: &str = "1.1";
/// Pinned in the workspace Cargo.toml and checked by a test.
pub const SOROBAN_SDK: &str = "30.0.0";

pub struct Input<'a> {
    pub scenario: &'a Scenario,
    pub candidate: &'a Candidate,
    pub baseline_sha256: String,
    pub candidate_sha256: String,
    pub intended_ignored: bool,
    pub run: &'a Outcome,
}

pub fn exit_code(verdict: &Verdict) -> i32 {
    verdict.outcome as i32
}

fn outcome_name(o: Result_) -> &'static str {
    match o {
        Result_::Pass => "pass",
        Result_::Regression => "regression",
        Result_::Incomplete => "incomplete",
    }
}

fn status(f: &Finding) -> (&'static str, String) {
    match &f.status {
        Status::Metadata(why) => ("metadata", why.clone()),
        Status::Expected(why) => ("expected", why.clone()),
        Status::Unexpected => ("unexpected", String::new()),
        Status::Incomplete => ("incomplete", String::new()),
    }
}

fn kind_name(k: Kind) -> String {
    format!("{k:?}")
}

fn counts(v: &Verdict) -> BTreeMap<&'static str, usize> {
    let mut out = BTreeMap::from([("expected", 0), ("incomplete", 0), ("metadata", 0), ("unexpected", 0)]);
    for f in &v.findings {
        *out.get_mut(status(f).0).unwrap() += 1;
    }
    out
}

fn rule_label(r: &harness::verdict::Expected) -> String {
    format!("{} / {:?} / {}", r.at, r.kind, r.what)
}

/// Why the run ended as it did, in the same order for every run.
fn reasons(v: &Verdict) -> Vec<String> {
    let mut out = vec![];
    let mut unexpected: BTreeMap<String, usize> = BTreeMap::new();
    for f in v.findings.iter().filter(|f| f.status == Status::Unexpected) {
        *unexpected.entry(kind_name(f.kind)).or_default() += 1;
    }
    if !unexpected.is_empty() {
        let list: Vec<_> = unexpected.iter().map(|(k, n)| format!("{k} x{n}")).collect();
        out.push(format!("unexpected findings: {}", list.join(", ")));
    }
    for r in &v.rejected_rules {
        out.push(format!("rejected rule: {r}"));
    }
    let gaps: BTreeSet<_> =
        v.findings.iter().filter(|f| f.status == Status::Incomplete).map(|f| f.what.clone()).collect();
    for g in gaps {
        out.push(format!("required evidence missing or not comparable: {g}"));
    }
    if v.outcome == Result_::Pass {
        out.push("no unexpected findings; required invariants held; no required evidence missing".into());
    }
    out
}

fn installed_name(c: &harness::Checkpoint) -> &'static str {
    match installed(c) {
        Installed::NotDue => "not applicable",
        Installed::Verified => "verified",
        Installed::Mismatch(_) => "mismatch",
        Installed::Unavailable => "unavailable",
    }
}

/// What was not compared or not run, and why, as (checkpoint, reason).
fn skipped(report: &[harness::Checkpoint]) -> Vec<(&str, String)> {
    let mut out = vec![];
    for c in report {
        out.extend(c.not_compared.iter().map(|why| (c.at.as_str(), why.clone())));
        for (error, call) in [(&c.upgrade_error, "upgrade"), (&c.migration_error, "migration")] {
            if error.is_some() {
                out.push((c.at.as_str(), format!("everything after this checkpoint: not run, because the {call} call failed")));
            }
        }
    }
    out
}

fn invariant_counts(c: &harness::Checkpoint) -> Value {
    let (mut held, mut violated, mut unavailable, mut na) = (0, 0, 0, 0);
    for (_, i) in &c.candidate.invariants {
        match i {
            Invariant::Held => held += 1,
            Invariant::Violated(_) => violated += 1,
            Invariant::Unavailable(_) => unavailable += 1,
            Invariant::NotApplicable => na += 1,
        }
    }
    json!({"held": held, "violated": violated, "unavailable": unavailable, "not_applicable": na})
}

const CLAIMS: &str = "A pass means: for the declared scenario steps, from this pre-state, no unexpected \
differences were observed and the required invariants held. It is not a security audit or proof of \
upgrade safety. Authorization is recorded under host simulation; cryptographic signatures are not \
verified. Only the steps, probes and invariants the adapter defines are covered.";

pub fn json(i: &Input) -> Value {
    let (v, report) = (&i.run.verdict, &i.run.report);
    let rejected = &v.rejected_rules;
    let rules: Vec<Value> = i
        .run
        .rules
        .iter()
        .map(|r| {
            let label = rule_label(r);
            json!({
                "checkpoint": r.at, "category": kind_name(r.kind), "subject": r.what,
                "control": r.control, "candidate": r.candidate, "count": r.count, "reason": r.reason,
                "matched": !rejected.iter().any(|x| x.starts_with(&label)),
            })
        })
        .collect();
    let findings: Vec<Value> = v
        .findings
        .iter()
        .map(|f| {
            let (state, why) = status(f);
            let detail = state != "metadata"; // metadata keeps its reason only; raw.txt has the recordings
            json!({
                "checkpoint": f.at, "category": kind_name(f.kind), "subject": f.what, "status": state,
                "reason": why,
                "control": if detail { f.control.as_str() } else { "" },
                "candidate": if detail { f.candidate.as_str() } else { "" },
            })
        })
        .collect();
    let checkpoints: Vec<Value> = report
        .iter()
        .map(|c| json!({"name": c.at, "probes_control": c.control.observation.probes.len(),
                        "probes_candidate": c.candidate.observation.probes.len(),
                        "invariants_candidate": invariant_counts(c),
                        "candidate_installed": installed_name(c)}))
        .collect();
    let skips: Vec<Value> =
        skipped(report).into_iter().map(|(at, why)| json!({"checkpoint": at, "reason": why})).collect();
    let steps = report.iter().filter(|c| !matches!(c.at.as_str(), "before upgrade" | "after upgrade" | "after migration")).count();
    json!({
        "schema_version": SCHEMA_VERSION,
        "tool": {"name": "upgradeproof", "version": env!("CARGO_PKG_VERSION"), "soroban_sdk": SOROBAN_SDK},
        "scenario": {"id": i.scenario.id, "about": i.scenario.about},
        "baseline": {"wasm_file": i.scenario.baseline_wasm, "wasm_sha256": i.baseline_sha256},
        "candidate": {"id": i.candidate.id, "about": i.candidate.about, "wasm_file": i.candidate.wasm,
                      "wasm_sha256": i.candidate_sha256},
        "verdict": {"outcome": outcome_name(v.outcome), "exit_code": exit_code(v),
                    "incomplete_evidence": v.incomplete, "reasons": reasons(v)},
        "coverage": {"checkpoints": checkpoints, "scenario_steps": steps, "skipped": skips},
        "intended_changes": {"declared_rules_ignored_by_flag": i.intended_ignored, "rules": rules,
                             "rejected": rejected},
        "findings": findings,
        "finding_counts": counts(v),
        "claims": CLAIMS,
    })
}

fn clip(text: &str, max: usize) -> String {
    let one: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= max {
        one
    } else {
        format!("{}…", one.chars().take(max).collect::<String>())
    }
}

fn cell(text: &str, max: usize) -> String {
    clip(text, max).replace('|', "\\|")
}

pub fn markdown(i: &Input) -> String {
    let (v, report) = (&i.run.verdict, &i.run.report);
    let headline = match v.outcome {
        Result_::Pass => "PASS",
        Result_::Regression => "BLOCKED: regression observed",
        Result_::Incomplete => "BLOCKED: evidence incomplete",
    };
    let mut out = format!("# UpgradeProof report\n\n**{headline}** (exit code {})", exit_code(v));
    if v.incomplete && v.outcome != Result_::Incomplete {
        out += " and required evidence is also incomplete";
    }
    out += &format!("\n\n| | |\n|---|---|\n| Scenario | `{}`: {} |\n", i.scenario.id, i.scenario.about);
    out += &format!("| Candidate | `{}`: {} |\n", i.candidate.id, i.candidate.about);
    out += &format!("| Baseline WASM | `{}` sha256 `{}` |\n", i.scenario.baseline_wasm, i.baseline_sha256);
    out += &format!("| Candidate WASM | `{}` sha256 `{}` |\n", i.candidate.wasm, i.candidate_sha256);
    out += &format!(
        "| Tool | upgradeproof {} (soroban-sdk {SOROBAN_SDK}), report schema {SCHEMA_VERSION} |\n\n",
        env!("CARGO_PKG_VERSION")
    );

    out += "## Why\n\n";
    for r in reasons(v) {
        out += &format!("- {}\n", clip(&r, 300));
    }

    out += "\n## Coverage\n\n| Checkpoint | Candidate code installed | Probes | Invariants held | Violated | Unavailable | Not applicable |\n|---|---|---:|---:|---:|---:|---:|\n";
    for c in report {
        let n = invariant_counts(c);
        out += &format!(
            "| {} | {} | {} | {} | {} | {} | {} |\n",
            cell(&c.at, 60), installed_name(c), c.candidate.observation.probes.len(), n["held"], n["violated"], n["unavailable"], n["not_applicable"]
        );
    }

    let skips = skipped(report);
    out += &format!("\n### Comparisons skipped ({})\n\n", skips.len());
    if skips.is_empty() {
        out += "None.\n";
    }
    for (at, why) in skips {
        out += &format!("- {}: {why}\n", cell(at, 60));
    }

    out += "\n## Declared intended changes\n\n";
    if i.intended_ignored {
        out += "Ignored: `--no-intended-changes` was given.\n";
    } else if i.run.rules.is_empty() {
        out += "None declared for this candidate.\n";
    } else {
        for r in &i.run.rules {
            let matched = !v.rejected_rules.iter().any(|x| x.starts_with(&rule_label(r)));
            out += &format!(
                "- {} `{:?}` `{}`: {} ({})\n",
                cell(&r.at, 60), r.kind, cell(&r.what, 60), r.reason, if matched { "matched" } else { "NOT matched" }
            );
        }
    }

    let open: Vec<_> = v.findings.iter().filter(|f| matches!(f.status, Status::Unexpected | Status::Incomplete)).collect();
    out += &format!("\n## Findings that block ({})\n\n", open.len());
    if open.is_empty() {
        out += "None.\n";
    } else {
        out += "| Checkpoint | Category | Subject | Status | Control | Candidate |\n|---|---|---|---|---|---|\n";
        for f in &open {
            out += &format!(
                "| {} | {:?} | {} | {} | {} | {} |\n",
                cell(&f.at, 40), f.kind, cell(&f.what, 90), status(f).0, cell(&f.control, 90), cell(&f.candidate, 90)
            );
        }
        out += "\nValues are shortened here; `report.json` has them in full and `raw.txt` has the recordings.\n";
    }

    let expected: Vec<_> = v.findings.iter().filter(|f| matches!(f.status, Status::Expected(_))).collect();
    out += &format!("\n## Expected changes shown ({})\n\n", expected.len());
    if expected.is_empty() {
        out += "None.\n";
    }
    for f in expected {
        out += &format!("- {} `{:?}` {}: {}\n", cell(&f.at, 60), f.kind, cell(&f.what, 80), status(f).1);
    }

    let c = counts(v);
    out += &format!(
        "\n## Counts\n\nUnexpected {}, incomplete {}, expected {}, metadata {} (explained by the upgrade itself or the test tool; listed in `report.json`).\n",
        c["unexpected"], c["incomplete"], c["expected"], c["metadata"]
    );
    out += &format!("\n## What this result means\n\n{CLAIMS}\n");
    out
}
