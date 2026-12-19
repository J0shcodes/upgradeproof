//! `upgradeproof`: rehearse an in-place Soroban upgrade and gate on the result.
//!
//! Exit codes: 0 pass; 1 regression observed (also when evidence is missing as
//! well); 2 invalid input, infrastructure failure or required evidence missing.
mod registry;
mod report;

use std::{
    fs,
    panic::{catch_unwind, set_hook, AssertUnwindSafe},
    path::{Path, PathBuf},
    process::exit,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use harness::verdict::raw;
use registry::{find_scenario, Intended, SCENARIOS};
use soroban_sdk::{testutils::EnvTestConfig, Bytes, Env};

const USAGE: &str = "\
upgradeproof: rehearse an in-place Soroban upgrade on existing state and gate on the result

USAGE
  upgradeproof list
  upgradeproof check --scenario <id> --candidate <id> [--out-dir <dir>] [--wasm-dir <dir>]
                     [--no-intended-changes]
  upgradeproof --help

COMMANDS
  list    Show the compiled scenarios and candidates
  check   Rehearse one candidate and print or write the report

OPTIONS
  --scenario <id>          Scenario from `list`
  --candidate <id>         Candidate of that scenario, also from `list`
  --out-dir <dir>          Write report.json, report.md, raw.txt and metadata.json here
                           (without it, the Markdown report goes to stdout).
                           An earlier report there is moved to superseded-<n> first
  --wasm-dir <dir>         Directory with the built .wasm files
                           [default: target/wasm32v1-none/release]
  --no-intended-changes    Ignore the candidate's declared intended changes

EXIT CODES
  0  pass: no unexpected differences and required evidence present
  1  regression observed (evidence may also be incomplete; the report says so)
  2  invalid input, infrastructure failure, or required evidence missing

Candidates are the compiled examples, not arbitrary WASM files. To rehearse your own
contract, write an adapter (docs/ADAPTER_GUIDE.md). A pass is not an audit.
";

fn fail(message: impl std::fmt::Display) -> ! {
    eprintln!("error: {message}");
    exit(2);
}

#[derive(Default)]
struct Options {
    scenario: Option<String>,
    candidate: Option<String>,
    out_dir: Option<PathBuf>,
    wasm_dir: Option<PathBuf>,
    no_intended: bool,
}

fn parse(args: &[String]) -> Options {
    let mut o = Options::default();
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let mut value = |name: &str| {
            it.next().cloned().unwrap_or_else(|| fail(format!("{name} needs a value")))
        };
        match flag.as_str() {
            "--scenario" => o.scenario = Some(value("--scenario")),
            "--candidate" => o.candidate = Some(value("--candidate")),
            "--out-dir" => o.out_dir = Some(value("--out-dir").into()),
            "--wasm-dir" => o.wasm_dir = Some(value("--wasm-dir").into()),
            "--no-intended-changes" => o.no_intended = true,
            other => fail(format!("unknown option `{other}`; see `upgradeproof --help`")),
        }
    }
    o
}

fn list() {
    println!("Scenarios and candidates (names for `check --scenario` and `--candidate`):\n");
    for s in SCENARIOS {
        println!("{}\n  {}\n  baseline: {}", s.id, s.about, s.baseline_wasm);
        for c in s.candidates {
            let declared = if c.intended.is_empty() { "no intended changes" } else { "declares intended changes" };
            println!("    {:<22} {}; {declared} ({})", c.id, c.about, c.wasm);
        }
        println!();
    }
}

fn read_wasm(dir: &Path, file: &str) -> Vec<u8> {
    let path = dir.join(file);
    let bytes = fs::read(&path).unwrap_or_else(|e| {
        fail(format!(
            "cannot read {}: {e}. Build the fixtures with scripts/build_fixtures.sh or pass --wasm-dir",
            path.display()
        ))
    });
    if !bytes.starts_with(b"\0asm") {
        fail(format!("{} is not a WebAssembly file (missing the \\0asm header)", path.display()));
    }
    bytes
}

/// SHA-256 from the Soroban host, so no hashing dependency is needed.
fn sha256(data: &[u8]) -> String {
    let env = Env::new_with_config(EnvTestConfig { capture_snapshot_at_drop: false });
    let digest = env.crypto().sha256(&Bytes::from_slice(&env, data));
    digest.to_array().iter().map(|b| format!("{b:02x}")).collect()
}

const REPORT_FILES: [&str; 4] = ["metadata.json", "raw.txt", "report.md", "report.json"];

/// Moves an earlier run's files into `superseded-<n>`, unchanged. Called before
/// anything else can fail, so a failed run never leaves an old result in place.
fn set_aside_earlier_report(dir: &Path) {
    let old: Vec<_> = REPORT_FILES.iter().filter(|f| dir.join(f).symlink_metadata().is_ok()).collect();
    if old.is_empty() {
        return;
    }
    let aside = (1..).map(|n| dir.join(format!("superseded-{n}"))).find(|p| p.symlink_metadata().is_err()).unwrap();
    let moved = fs::create_dir(&aside)
        .and_then(|()| old.iter().try_for_each(|f| fs::rename(dir.join(f), aside.join(f))));
    if let Err(e) = moved {
        fail(format!("cannot move the earlier report in {} aside: {e}", dir.display()));
    }
    eprintln!("note: earlier report moved to {}", aside.display());
}

/// Writes every file under a temporary name first, so that a failed write
/// leaves no file that looks like a finished report.
fn write_all(dir: &Path, files: &[(&str, String)]) {
    let part = |name: &str| dir.join(format!("{name}.partial"));
    for (name, text) in files {
        fs::write(part(name), text).unwrap_or_else(|e| fail(format!("cannot write {}: {e}", part(name).display())));
    }
    for (name, _) in files {
        fs::rename(part(name), dir.join(name))
            .unwrap_or_else(|e| fail(format!("cannot write {}: {e}", dir.join(name).display())));
    }
}

fn check(o: Options) -> ! {
    let started = Instant::now();
    let scenario_id = o.scenario.unwrap_or_else(|| fail("--scenario is required; see `upgradeproof list`"));
    let candidate_id = o.candidate.unwrap_or_else(|| fail("--candidate is required; see `upgradeproof list`"));
    let scenario = find_scenario(&scenario_id)
        .unwrap_or_else(|| fail(format!("unknown scenario `{scenario_id}`; see `upgradeproof list`")));
    let candidate = scenario.find_candidate(&candidate_id).unwrap_or_else(|| {
        fail(format!("scenario `{scenario_id}` has no candidate `{candidate_id}`; see `upgradeproof list`"))
    });

    // Fail early on the output location, before the (slower) rehearsal.
    if let Some(dir) = &o.out_dir {
        fs::create_dir_all(dir).unwrap_or_else(|e| fail(format!("cannot create {}: {e}", dir.display())));
    }
    let wasm_dir = o.wasm_dir.unwrap_or_else(|| PathBuf::from("target/wasm32v1-none/release"));
    let baseline = read_wasm(&wasm_dir, scenario.baseline_wasm);
    let candidate_wasm = read_wasm(&wasm_dir, candidate.wasm);

    // Errors inside the rehearsal (mismatched branches, host errors) panic.
    // They become exit code 2 here, never 0.
    set_hook(Box::new(|_| {}));
    let intended: &[Intended] = if o.no_intended { &[] } else { candidate.intended };
    let run = catch_unwind(AssertUnwindSafe(|| registry::run(scenario, &baseline, &candidate_wasm, intended)))
        .unwrap_or_else(|payload| {
            let text = payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_else(|| "unknown failure".into());
            let short: String = text.lines().next().unwrap_or("").chars().take(300).collect();
            fail(format!("the rehearsal could not be completed: {short}"))
        });

    let input = report::Input {
        scenario,
        candidate,
        baseline_sha256: sha256(&baseline),
        candidate_sha256: sha256(&candidate_wasm),
        intended_ignored: o.no_intended,
        run: &run,
    };
    let markdown = report::markdown(&input);
    let code = report::exit_code(&run.verdict);
    let counts = |s: &str| {
        let wanted = |f: &&harness::verdict::Finding| format!("{:?}", f.status).starts_with(s);
        run.verdict.findings.iter().filter(wanted).count()
    };

    match &o.out_dir {
        Some(dir) => {
            let json = serde_json::to_string_pretty(&report::json(&input)).expect("report is valid JSON");
            let finished = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            let meta = serde_json::json!({
                "finished_unix_seconds": finished,
                "duration_ms": started.elapsed().as_millis() as u64,
                "note": "run metadata only; excluded from the deterministic report files",
            });
            let meta = serde_json::to_string_pretty(&meta).unwrap() + "\n";
            let [a, b, c, d] = REPORT_FILES;
            write_all(dir, &[(a, meta), (b, raw(&run.report)), (c, markdown), (d, json + "\n")]);
            println!("scenario {scenario_id}, candidate {candidate_id}");
            println!(
                "outcome: {} (exit code {code}){}",
                format!("{:?}", run.verdict.outcome).to_lowercase(),
                if run.verdict.incomplete && code != 2 { ", required evidence also incomplete" } else { "" }
            );
            println!("unexpected {}, incomplete {}", counts("Unexpected"), counts("Incomplete"));
            println!("report written to {}", dir.display());
        }
        None => print!("{markdown}"),
    }
    exit(code);
}

fn main() {
    // With panic = "abort" (a --release build) a failure inside the rehearsal
    // would kill the process with a signal instead of exit code 2. Refuse.
    if cfg!(panic = "abort") {
        fail("this build aborts on panic, so errors cannot be reported as exit code 2; build without --release");
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None | Some("--help") | Some("-h") | Some("help") => print!("{USAGE}"),
        Some("list") => list(),
        Some("check") => {
            // Before parsing: a mistyped option is a failed run too.
            for pair in args.windows(2).filter(|p| p[0] == "--out-dir") {
                set_aside_earlier_report(Path::new(&pair[1]));
            }
            check(parse(&args[1..]))
        }
        Some(other) => fail(format!("unknown command `{other}`; see `upgradeproof --help`")),
    }
}
