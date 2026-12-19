//! Process-level tests: every check runs the real `upgradeproof` binary and
//! reads its exit status. Expected exit codes are those written in
//! the stage plan (C1-C18, R1-R5, not published) before the CLI existed.
use std::{fs, path::PathBuf, process::Command};

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_upgradeproof");

fn wasm_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/wasm32v1-none/release")
}

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

fn run(args: &[&str]) -> Run {
    let out = Command::new(BIN).args(args).output().expect("the binary starts");
    Run {
        // A signal (no code) is reported as -1 and fails every comparison.
        code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into(),
        stderr: String::from_utf8_lossy(&out.stderr).into(),
    }
}

/// Run `check` into a fresh output directory with the real fixtures.
fn check(tag: &str, scenario: &str, candidate: &str, extra: &[&str]) -> (Run, PathBuf) {
    let out = scratch(tag);
    let (w, o) = (wasm_dir(), out.clone());
    let mut args = vec!["check", "--scenario", scenario, "--candidate", candidate];
    args.extend(["--wasm-dir", w.to_str().unwrap(), "--out-dir", o.to_str().unwrap()]);
    args.extend(extra);
    (run(&args), out)
}

fn report(dir: &PathBuf) -> Value {
    serde_json::from_str(&fs::read_to_string(dir.join("report.json")).unwrap()).expect("valid JSON")
}

fn open_subjects(r: &Value) -> Vec<String> {
    let findings = r["findings"].as_array().unwrap();
    let open = findings.iter().filter(|f| matches!(f["status"].as_str(), Some("unexpected" | "incomplete")));
    open.map(|f| format!("{}:{}", f["category"].as_str().unwrap(), f["subject"].as_str().unwrap())).collect()
}

/// C1
#[test]
fn help_and_list_exit_zero() {
    for args in [&[][..], &["--help"], &["-h"]] {
        let r = run(args);
        assert_eq!(r.code, 0, "{args:?}");
        assert!(r.stdout.contains("USAGE") && r.stdout.contains("EXIT CODES"), "{args:?}");
    }
    let list = run(&["list"]);
    assert_eq!(list.code, 0);
    for id in ["vault", "vault-migration", "vesting", "vault-empty", "state-bug", "units-bug"] {
        assert!(list.stdout.contains(id), "{id}");
    }
}

/// C2-C13, R1, R5: the exit code, the verdict recorded in the report, and the
/// reasons for it, for every compiled candidate.
#[test]
fn exit_codes_by_candidate() {
    // (scenario, candidate, expected exit code)
    let table = [
        ("vault", "identity", 0),
        ("vault", "compatible", 0),
        ("vault", "event", 0),
        ("vault", "state-bug", 1),
        ("vault", "auth-bug", 1),
        ("vault", "open-upgrade", 1),
        ("vault", "no-upgrade", 1),
        ("vault", "event-and-unrelated", 1),
        ("vault-migration", "compatible", 0),
        ("vault-migration", "migration-fails", 1),
        ("vesting", "identity", 0),
        ("vesting", "compatible", 0),
        ("vesting", "units-bug", 1),
        ("vesting", "open-upgrade", 1),
        ("vault-empty", "identity", 2),
    ];
    for (scenario, candidate, want) in table {
        let (r, dir) = check(&format!("exit_{scenario}_{candidate}"), scenario, candidate, &[]);
        assert_eq!(r.code, want, "{scenario} {candidate}: {}", r.stderr);
        let rep = report(&dir);
        assert_eq!(rep["verdict"]["exit_code"], want, "{scenario} {candidate}: report agrees with the process");
        for field in ["schema_version", "tool", "scenario", "baseline", "candidate", "verdict", "coverage", "intended_changes", "findings", "finding_counts", "claims"] {
            assert!(rep.get(field).is_some(), "{field} missing from {scenario} {candidate}");
        }
        assert!(["pass", "regression", "incomplete"].contains(&rep["verdict"]["outcome"].as_str().unwrap()));
        assert_eq!(rep["verdict"]["reasons"].as_array().unwrap().is_empty(), false);
        for file in ["report.md", "raw.txt", "metadata.json"] {
            assert!(dir.join(file).exists(), "{file}");
        }
        println!("{scenario:16} {candidate:20} exit {}", r.code);
    }
}

/// UP04, UP05, UP07-UP10: the reasons are the right ones, not just the right number.
#[test]
fn blocking_reasons_are_specific() {
    let (_, d) = check("why_state", "vault", "state-bug", &[]);
    let r = report(&d);
    let open = open_subjects(&r);
    assert!(open.iter().any(|s| s.starts_with("Invariant:")), "{open:?}");
    assert_eq!(r["verdict"]["incomplete_evidence"], true, "Bob's withdrawal fails in the candidate only");

    let (_, d) = check("why_auth", "vault", "auth-bug", &[]);
    assert!(open_subjects(&report(&d)).contains(&"Auth:required auth".to_string()));

    // The version change is declared; the event is not. Only the version blocks... and vice versa:
    let (_, d) = check("why_unrelated", "vault", "event-and-unrelated", &[]);
    let open = open_subjects(&report(&d));
    assert!(!open.is_empty() && open.iter().all(|s| s == "Observable:vault.version"), "{open:?}");

    let (_, d) = check("why_migration", "vault-migration", "migration-fails", &[]);
    let r = report(&d);
    assert!(open_subjects(&r).contains(&"Migration:migration call".to_string()));
    let names: Vec<_> = r["coverage"]["checkpoints"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap().to_string()).collect();
    assert_eq!(names, ["before upgrade", "after upgrade", "after migration"], "replay stopped");

    let (_, d) = check("why_units", "vesting", "units-bug", &[]);
    let open = open_subjects(&report(&d));
    assert!(open.iter().any(|s| s.starts_with("Invariant:")), "{open:?}");

    let (_, d) = check("why_empty", "vault-empty", "identity", &[]);
    assert!(open_subjects(&report(&d)).contains(&"Coverage:scenario has no steps".to_string()));
}

/// UP06: intended changes appear as expected, with their reasons, and pass.
#[test]
fn intended_changes_are_shown() {
    for (scenario, candidate, subject) in [("vault", "compatible", "vault.version"), ("vault", "event", "event added"), ("vesting", "compatible", "vesting.version")] {
        let (r, d) = check(&format!("exp_{scenario}_{candidate}"), scenario, candidate, &[]);
        assert_eq!(r.code, 0);
        let rep = report(&d);
        let shown: Vec<_> = rep["findings"].as_array().unwrap().iter().filter(|f| f["status"] == "expected" && f["subject"] == subject).collect();
        assert!(!shown.is_empty() && shown.iter().all(|f| !f["reason"].as_str().unwrap().is_empty()), "{candidate}");
        assert!(rep["intended_changes"]["rules"].as_array().unwrap().iter().all(|r| r["matched"] == true));
        assert!(fs::read_to_string(d.join("report.md")).unwrap().contains("Expected changes shown"));
    }
}

/// UP07 through the process: without the declaration, the same candidate blocks.
#[test]
fn undeclared_intended_changes_block() {
    let (r, d) = check("no_intended", "vault", "compatible", &["--no-intended-changes"]);
    assert_eq!(r.code, 1);
    let rep = report(&d);
    assert_eq!(rep["intended_changes"]["declared_rules_ignored_by_flag"], true);
    let open = open_subjects(&rep);
    assert!(!open.is_empty() && open.iter().all(|s| s == "Observable:vault.version"), "{open:?}");
}

/// C14-C17: malformed input and infrastructure errors are exit code 2, with a message.
#[test]
fn invalid_inputs_exit_two() {
    let w = wasm_dir();
    let w = w.to_str().unwrap();
    let cases: Vec<(&str, Vec<&str>, &str)> = vec![
        ("unknown command", vec!["frobnicate"], "unknown command"),
        ("check without arguments", vec!["check"], "--scenario is required"),
        ("missing candidate", vec!["check", "--scenario", "vault"], "--candidate is required"),
        ("unknown scenario", vec!["check", "--scenario", "nope", "--candidate", "identity"], "unknown scenario"),
        ("unknown candidate", vec!["check", "--scenario", "vault", "--candidate", "nope"], "no candidate"),
        ("unknown flag", vec!["check", "--bogus"], "unknown option"),
        ("flag without value", vec!["check", "--scenario"], "needs a value"),
        ("wasm dir missing", vec!["check", "--scenario", "vault", "--candidate", "identity", "--wasm-dir", "/nonexistent-dir"], "cannot read"),
        ("not wasm", vec!["check", "--scenario", "vault", "--candidate", "identity", "--wasm-dir", w, "--out-dir", "/dev/null/x"], "cannot create"),
    ];
    for (label, args, message) in cases {
        let r = run(&args);
        assert_eq!(r.code, 2, "{label}: {}", r.stderr);
        assert!(r.stderr.contains(message), "{label}: {}", r.stderr);
        assert!(r.stdout.is_empty() || !r.stdout.contains("PASS"), "{label}");
    }
}

/// C16: unusable candidate files never give 0.
#[test]
fn corrupt_candidate_files_exit_two() {
    let dir = scratch("corrupt");
    for f in ["vault_v1.wasm", "vault_v2_compat.wasm"] {
        fs::copy(wasm_dir().join(f), dir.join(f)).unwrap();
    }
    let args = |tag: &str| {
        let out = scratch(tag);
        (vec!["check".to_string(), "--scenario".into(), "vault".into(), "--candidate".into(), "compatible".into(),
              "--wasm-dir".into(), dir.to_str().unwrap().into(), "--out-dir".into(), out.to_str().unwrap().into()], out)
    };
    // 1. Not WebAssembly at all.
    fs::write(dir.join("vault_v2_compat.wasm"), b"this is not a contract").unwrap();
    let (a, _) = args("corrupt_text");
    let r = run(&a.iter().map(String::as_str).collect::<Vec<_>>());
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(r.stderr.contains("not a WebAssembly file"), "{}", r.stderr);
    // 2. A WebAssembly header followed by garbage.
    let mut bad = b"\0asm\x01\0\0\0".to_vec();
    bad.extend(std::iter::repeat(0xAB).take(64));
    fs::write(dir.join("vault_v2_compat.wasm"), bad).unwrap();
    let (a, out) = args("corrupt_header");
    let r = run(&a.iter().map(String::as_str).collect::<Vec<_>>());
    println!("header-only garbage: exit {} {}", r.code, r.stderr.lines().next().unwrap_or(""));
    assert_ne!(r.code, 0, "garbage must never pass");
    assert!(r.code == 2 || report(&out)["verdict"]["outcome"] == "regression");
    // 3. An empty file.
    fs::write(dir.join("vault_v2_compat.wasm"), b"").unwrap();
    let (a, _) = args("corrupt_empty");
    assert_eq!(run(&a.iter().map(String::as_str).collect::<Vec<_>>()).code, 2);
}

/// C17: an output directory that cannot be written is exit code 2, and the
/// run does not claim success.
#[test]
fn unwritable_output_exits_two() {
    let base = scratch("blocked_out");
    let file = base.join("a-regular-file");
    fs::write(&file, "x").unwrap();
    let under = file.join("sub");
    let w = wasm_dir();
    let r = run(&["check", "--scenario", "vault", "--candidate", "identity", "--wasm-dir", w.to_str().unwrap(), "--out-dir", under.to_str().unwrap()]);
    assert_eq!(r.code, 2);
    assert!(r.stderr.contains("cannot create"), "{}", r.stderr);
    assert!(!r.stdout.contains("outcome: pass"));
}

/// R2, R3, R4: two runs in separate processes give identical report files; the
/// reports carry no paths; the recorded hashes are the pinned artefact digests.
#[test]
fn reports_are_deterministic_clean_and_hashed() {
    for (scenario, candidate) in [("vault", "state-bug"), ("vesting", "units-bug"), ("vault", "compatible")] {
        let (a, b) = (check(&format!("det_a_{candidate}"), scenario, candidate, &[]).1, check(&format!("det_b_{candidate}"), scenario, candidate, &[]).1);
        for f in ["report.json", "report.md", "raw.txt"] {
            assert_eq!(fs::read(a.join(f)).unwrap(), fs::read(b.join(f)).unwrap(), "{candidate}: {f}");
        }
        for f in ["report.json", "report.md", "raw.txt"] {
            let text = fs::read_to_string(a.join(f)).unwrap();
            for forbidden in ["/home/", env!("CARGO_TARGET_TMPDIR"), "target/wasm32v1-none"] {
                assert!(!text.contains(forbidden), "{candidate}: {f} contains {forbidden}");
            }
        }
        // Metadata is where the clock lives; it is not compared.
        assert!(fs::read_to_string(a.join("metadata.json")).unwrap().contains("finished_unix_seconds"));
    }
    let digests = [
        ("vault", "state-bug", "834cb3e1804a435b3f8f5015811786a67e048d642fe0bc1ab76f38dfae51c26a", "70b31f0c63330e98dc005c7a8e5d377eea61da94a60efecdfb8e69005e101d91"),
        ("vesting", "units-bug", "1cf9de4068572131e2095ead07f7916fbc64bcde0f230949dc00ca6538304e12", "fea2d1a144e48dec679c4394de8eb2047cbcebd7d2ecb5b86773aada7636f88e"),
    ];
    for (scenario, candidate, base, cand) in digests {
        let rep = report(&check(&format!("hash_{candidate}"), scenario, candidate, &[]).1);
        assert_eq!(rep["baseline"]["wasm_sha256"], base);
        assert_eq!(rep["candidate"]["wasm_sha256"], cand);
    }
}

/// The SDK version printed in reports is the one pinned in the workspace.
#[test]
fn reported_sdk_version_matches_the_pin() {
    let manifest = fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml")).unwrap();
    assert!(manifest.contains("soroban-sdk = \"=30.0.0\""));
    let (_, d) = check("sdk_pin", "vault", "identity", &[]);
    assert_eq!(report(&d)["tool"]["soroban_sdk"], "30.0.0");
}

/// Without --out-dir the Markdown report goes to stdout and nothing is written.
#[test]
fn markdown_to_stdout_without_out_dir() {
    let w = wasm_dir();
    let r = run(&["check", "--scenario", "vault", "--candidate", "state-bug", "--wasm-dir", w.to_str().unwrap()]);
    assert_eq!(r.code, 1);
    assert!(r.stdout.starts_with("# UpgradeProof report"));
    assert!(r.stdout.contains("Findings that block") && r.stdout.contains("What this result means"));
}

// ---- P6 repair: F5 (skipped comparisons), F6 (stale reports)

/// F5: what was not compared is in both main reports, with the reason.
#[test]
fn skipped_comparisons_are_disclosed() {
    let skipped = |r: &Value| -> Vec<(String, String)> {
        let list = r["coverage"]["skipped"].as_array().unwrap();
        list.iter().map(|s| (s["checkpoint"].as_str().unwrap().into(), s["reason"].as_str().unwrap().into())).collect()
    };
    let why = "auth and events: the step failed in at least one branch";
    let (r, d) = check("skip_pass", "vault", "compatible", &[]);
    assert_eq!(r.code, 0);
    let want = [("BobOverdraws(10000)", why), ("StrangerUpgrades", why)].map(|(a, b)| (a.to_string(), b.to_string()));
    assert_eq!(skipped(&report(&d)), want);
    let md = fs::read_to_string(d.join("report.md")).unwrap();
    assert!(md.contains("### Comparisons skipped (2)") && md.contains(&format!("- BobOverdraws(10000): {why}")), "{md}");

    let (_, d) = check("skip_migration", "vault-migration", "migration-fails", &[]);
    let stopped = "everything after this checkpoint: not run, because the migration call failed";
    assert_eq!(skipped(&report(&d)), [("after migration".to_string(), stopped.to_string())]);
    assert!(fs::read_to_string(d.join("report.md")).unwrap().contains(stopped));

    let (_, d) = check("skip_none", "vault-empty", "identity", &[]);
    assert!(skipped(&report(&d)).is_empty());
    assert!(fs::read_to_string(d.join("report.md")).unwrap().contains("### Comparisons skipped (0)\n\nNone."));
}

/// Verified at every checkpoint after the upgrade, and shown.
#[test]
fn installed_code_is_reported() {
    let (_, d) = check("installed", "vault", "compatible", &[]);
    let r = report(&d);
    let states: Vec<_> = r["coverage"]["checkpoints"].as_array().unwrap().iter().map(|c| c["candidate_installed"].as_str().unwrap()).collect();
    assert_eq!(states[0], "not applicable");
    assert!(states[1..].iter().all(|s| *s == "verified"), "{states:?}");
}

/// F6: after any failed run the directory holds no current report, and the
/// earlier one is kept, byte for byte.
#[test]
fn a_failed_run_never_leaves_an_old_report_in_place() {
    const FILES: [&str; 4] = ["report.json", "report.md", "raw.txt", "metadata.json"];
    let w = wasm_dir();
    let w = w.to_str().unwrap();
    let base = ["check", "--scenario", "vault", "--candidate", "identity", "--wasm-dir"];
    let failures: [(&str, Vec<&str>); 4] = [
        ("missing WASM", [&base[..], &["/nonexistent-dir"]].concat()),
        ("unknown candidate", vec!["check", "--scenario", "vault", "--candidate", "nope", "--wasm-dir", w]),
        ("missing scenario", vec!["check"]),
        ("mistyped option", [&base[..], &[w, "--bogus"]].concat()),
    ];
    for (i, (label, args)) in failures.iter().enumerate() {
        let (first, dir) = check(&format!("stale_{i}"), "vault", "identity", &[]);
        assert_eq!(first.code, 0);
        fs::write(dir.join("notes.txt"), "not ours").unwrap();
        let old: Vec<_> = FILES.iter().map(|f| fs::read(dir.join(f)).unwrap()).collect();
        let mut args = args.clone();
        // Before the bad option, as a user would type it.
        args.splice(1..1, ["--out-dir", dir.to_str().unwrap()]);
        let r = run(&args);
        assert_eq!(r.code, 2, "{label}: {}", r.stderr);
        for (f, before) in FILES.iter().zip(&old) {
            assert!(!dir.join(f).exists(), "{label}: stale {f}");
            assert_eq!(&fs::read(dir.join("superseded-1").join(f)).unwrap(), before, "{label}: {f} preserved");
        }
        assert_eq!(fs::read_to_string(dir.join("notes.txt")).unwrap(), "not ours");
    }
}

/// Repeated runs keep every earlier report; the current one is the latest.
#[test]
fn repeated_runs_keep_earlier_reports() {
    let (_, dir) = check("repeat", "vault", "identity", &[]);
    let w = wasm_dir();
    for (candidate, code) in [("state-bug", 1), ("compatible", 0)] {
        let r = run(&["check", "--scenario", "vault", "--candidate", candidate, "--wasm-dir", w.to_str().unwrap(), "--out-dir", dir.to_str().unwrap()]);
        assert_eq!(r.code, code);
        assert_eq!(report(&dir)["candidate"]["id"], candidate);
    }
    assert_eq!(report(&dir.join("superseded-1"))["candidate"]["id"], "identity");
    assert_eq!(report(&dir.join("superseded-2"))["candidate"]["id"], "state-bug");
    let left: Vec<_> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).filter(|f| f.ends_with(".partial")).collect();
    assert!(left.is_empty(), "{left:?}");
}

/// If a report file cannot be written, nothing that reads as a result is left.
#[test]
fn a_failed_write_leaves_no_report() {
    let dir = scratch("failed_write");
    fs::create_dir(dir.join("report.json.partial")).unwrap();
    let w = wasm_dir();
    let r = run(&["check", "--scenario", "vault", "--candidate", "identity", "--wasm-dir", w.to_str().unwrap(), "--out-dir", dir.to_str().unwrap()]);
    assert_eq!(r.code, 2, "{}", r.stderr);
    assert!(!dir.join("report.json").exists() && !dir.join("report.md").exists());
}

/// F2 through the process: the open and removed upgrade functions block for
/// the right reason; good candidates pass both new steps.
#[test]
fn upgrade_access_blocks_for_the_right_reason() {
    let installed = "Executable:target does not run the supplied candidate".to_string();
    for scenario in ["vault", "vesting"] {
        let (_, d) = check(&format!("why_open_{scenario}"), scenario, "open-upgrade", &[]);
        let open = open_subjects(&report(&d));
        assert!(open.contains(&installed) && open.contains(&"Execution:candidate: declared outcome not met".to_string()), "{open:?}");
        let (r, d) = check(&format!("access_{scenario}"), scenario, "compatible", &[]);
        assert_eq!(r.code, 0);
        let names: Vec<_> = report(&d)["coverage"]["checkpoints"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap().to_string()).collect();
        assert_eq!(names[names.len() - 2..], ["AdminUpgradesInACopy", "StrangerUpgrades"]);
    }
    let (_, d) = check("why_no_upgrade", "vault", "no-upgrade", &[]);
    let r = report(&d);
    let blocking: Vec<_> = r["findings"].as_array().unwrap().iter().filter(|f| f["status"] == "unexpected").collect();
    assert!(!blocking.is_empty() && blocking.iter().all(|f| f["checkpoint"] == "AdminUpgradesInACopy"), "{blocking:?}");
}
