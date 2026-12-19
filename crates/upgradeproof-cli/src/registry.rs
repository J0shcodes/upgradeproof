//! The compiled scenarios and candidates the CLI knows. This is data: names,
//! file names, descriptions and the changes a developer declares as intended.
//! **No verdict is stored here.** Whether a candidate passes is decided only
//! by `harness::verdict::judge` from what the rehearsal observes.
use harness::{
    rehearse,
    verdict::{judge, Expected, Kind, Verdict},
    Checkpoint, ScenarioAdapter,
};
use upgradeproof_examples::{
    upgrade_checks::WithUpgradeChecks,
    vault::{deposited_event_rule, VaultAdapter},
    vesting::VestingAdapter,
    vesting_checkpoint::{last_claim_rules, VestingCheckpointAdapter},
    NoSteps,
};

/// A change the developer declares as intended for a candidate.
pub enum Intended {
    /// A probe whose value changes, expected at every checkpoint after the upgrade.
    Observable {
        what: &'static str,
        control: &'static str,
        candidate: &'static str,
        reason: &'static str,
    },
    /// The exact `deposited` event the event candidate emits (vault only).
    VaultDepositedEvent,
    /// The new `LastClaim(Address)` entries (P6 challenge scenario only).
    LastClaimEntries,
}

pub struct Candidate {
    pub id: &'static str,
    pub wasm: &'static str,
    pub about: &'static str,
    pub intended: &'static [Intended],
}

#[derive(Clone, Copy)]
pub enum Adapter {
    Vault { migrates: bool },
    VaultNoSteps,
    Vesting,
    VestingCheckpoint,
}

pub struct Scenario {
    pub id: &'static str,
    pub about: &'static str,
    pub baseline_wasm: &'static str,
    pub adapter: Adapter,
    pub candidates: &'static [Candidate],
}

const VAULT_VERSION: Intended = Intended::Observable {
    what: "vault.version",
    control: "Ok(\"U32(1)\")",
    candidate: "Ok(\"U32(2)\")",
    reason: "the new version reports 2",
};
const VESTING_VERSION: Intended = Intended::Observable {
    what: "vesting.version",
    control: "Ok(\"U32(1)\")",
    candidate: "Ok(\"U32(2)\")",
    reason: "the new version reports 2",
};

pub static SCENARIOS: &[Scenario] = &[
    Scenario {
        id: "vault",
        about: "Token vault with two depositors; deposit, withdraw, an overdraw that must fail, and who may upgrade",
        baseline_wasm: "vault_v1.wasm",
        adapter: Adapter::Vault { migrates: false },
        candidates: &[
            Candidate { id: "identity", wasm: "vault_v1.wasm", about: "Upgrade to the same code", intended: &[] },
            Candidate { id: "compatible", wasm: "vault_v2_compat.wasm", about: "Only version() changes", intended: &[VAULT_VERSION] },
            Candidate { id: "event", wasm: "vault_v2c_event.wasm", about: "Adds a deposited event", intended: &[Intended::VaultDepositedEvent] },
            Candidate { id: "state-bug", wasm: "vault_v2a_state.wasm", about: "Balance key renamed without migration (defective, local only)", intended: &[VAULT_VERSION] },
            Candidate { id: "auth-bug", wasm: "vault_v2b_auth.wasm", about: "Holder approval removed from withdraw (defective, local only)", intended: &[VAULT_VERSION] },
            Candidate { id: "open-upgrade", wasm: "vault_v2_open_upgrade.wasm", about: "Anyone can upgrade (defective, local only)", intended: &[VAULT_VERSION] },
            Candidate { id: "no-upgrade", wasm: "vault_v2_no_upgrade.wasm", about: "Upgrade function removed (defective, local only)", intended: &[VAULT_VERSION] },
            Candidate { id: "event-and-unrelated", wasm: "vault_v2c_extra.wasm", about: "The event plus an undeclared version change", intended: &[Intended::VaultDepositedEvent] },
        ],
    },
    Scenario {
        id: "vault-migration",
        about: "The vault, with a migration run in the candidate straight after its upgrade",
        baseline_wasm: "vault_v1.wasm",
        adapter: Adapter::Vault { migrates: true },
        candidates: &[
            Candidate { id: "compatible", wasm: "vault_v2m_ok.wasm", about: "Migration succeeds", intended: &[VAULT_VERSION] },
            Candidate { id: "migration-fails", wasm: "vault_v2m_fail.wasm", about: "Migration rejects the existing state (defective, local only)", intended: &[VAULT_VERSION] },
        ],
    },
    Scenario {
        id: "vesting",
        about: "Linear token vesting with two schedules, one partly claimed; claims at fixed times, and who may upgrade",
        baseline_wasm: "vesting_v1.wasm",
        adapter: Adapter::Vesting,
        candidates: &[
            Candidate { id: "identity", wasm: "vesting_v1.wasm", about: "Upgrade to the same code", intended: &[] },
            Candidate { id: "compatible", wasm: "vesting_v2_compat.wasm", about: "Only version() changes", intended: &[VESTING_VERSION] },
            Candidate { id: "units-bug", wasm: "vesting_v2_units.wasm", about: "Clock read as milliseconds (defective, local only)", intended: &[VESTING_VERSION] },
            Candidate { id: "open-upgrade", wasm: "vesting_v2_open_upgrade.wasm", about: "Anyone can upgrade (defective, local only)", intended: &[VESTING_VERSION] },
        ],
    },
    Scenario {
        id: "p6-challenge",
        about: "Independent challenge: vesting with claims made before and after the upgrade",
        baseline_wasm: "vesting_v1.wasm",
        adapter: Adapter::VestingCheckpoint,
        candidates: &[
            Candidate { id: "identity", wasm: "vesting_v1.wasm", about: "Upgrade to the same code", intended: &[] },
            // The same declarations for both, as the challenge requires.
            Candidate { id: "compatible", wasm: "vesting_v2_compatible.wasm", about: "P6 challenge candidate (local only)", intended: &[VESTING_VERSION, Intended::LastClaimEntries] },
            Candidate { id: "defective", wasm: "vesting_v2_defective.wasm", about: "P6 challenge candidate (local only)", intended: &[VESTING_VERSION, Intended::LastClaimEntries] },
        ],
    },
    Scenario {
        id: "vault-empty",
        about: "Demonstration: the vault scenario with no steps. A run that replays nothing cannot pass",
        baseline_wasm: "vault_v1.wasm",
        adapter: Adapter::VaultNoSteps,
        candidates: &[Candidate { id: "identity", wasm: "vault_v1.wasm", about: "Upgrade to the same code", intended: &[] }],
    },
];

pub fn find_scenario(id: &str) -> Option<&'static Scenario> {
    SCENARIOS.iter().find(|s| s.id == id)
}

impl Scenario {
    pub fn find_candidate(&self, id: &str) -> Option<&'static Candidate> {
        self.candidates.iter().find(|c| c.id == id)
    }
}

/// What one rehearsal produced.
pub struct Outcome {
    pub report: Vec<Checkpoint>,
    pub rules: Vec<Expected>,
    pub verdict: Verdict,
}

/// Rehearse `candidate` against `baseline` and judge it. Panics (a branch
/// mismatch, a host error) are caught by the caller and become exit code 2.
pub fn run(scenario: &Scenario, baseline: &[u8], candidate: &[u8], intended: &[Intended]) -> Outcome {
    let vault = |migrates| VaultAdapter { current: baseline.to_vec(), migrates };
    match scenario.adapter {
        Adapter::Vault { migrates } => {
            let a = vault(migrates);
            go(&WithUpgradeChecks(vault(migrates)), candidate, intended, Some(&a), None)
        }
        Adapter::VaultNoSteps => {
            let a = vault(false);
            go(&NoSteps(vault(false)), candidate, intended, Some(&a), None)
        }
        Adapter::Vesting => {
            go(&WithUpgradeChecks(VestingAdapter { current: baseline.to_vec() }), candidate, intended, None, None)
        }
        Adapter::VestingCheckpoint => {
            let a = VestingCheckpointAdapter { current: baseline.to_vec() };
            go(&a, candidate, intended, None, Some(&a))
        }
    }
}

fn go<A: ScenarioAdapter>(
    adapter: &A,
    candidate: &[u8],
    intended: &[Intended],
    vault: Option<&VaultAdapter>,
    checkpoint: Option<&VestingCheckpointAdapter>,
) -> Outcome {
    let report = rehearse(adapter, candidate);
    let mut rules = vec![];
    for change in intended {
        match change {
            Intended::Observable { what, control, candidate, reason } => {
                // Declared once, matched exactly at every checkpoint after the upgrade.
                for c in report.iter().filter(|c| c.at != "before upgrade") {
                    rules.push(Expected {
                        at: c.at.clone(),
                        kind: Kind::Observable,
                        what: (*what).into(),
                        control: (*control).into(),
                        candidate: (*candidate).into(),
                        count: 1,
                        reason: (*reason).into(),
                    });
                }
            }
            Intended::VaultDepositedEvent => {
                rules.push(deposited_event_rule(vault.expect("the event rule belongs to a vault scenario")))
            }
            Intended::LastClaimEntries => {
                rules.extend(last_claim_rules(checkpoint.expect("the LastClaim rules belong to p6-challenge")))
            }
        }
    }
    let verdict = judge(&report, &rules);
    Outcome { report, rules, verdict }
}
