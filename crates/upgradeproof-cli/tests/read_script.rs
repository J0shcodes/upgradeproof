//! F8: scripts/p5_read.sh, run offline against stand-in `stellar` and `curl`
//! commands. Any failed, empty or malformed read fails the script and writes
//! nothing; zero balances are accepted. Nothing touches the network.
use std::{fs, path::PathBuf, process::Command};

#[test]
fn testnet_read_script_fails_on_missing_values() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let script = root.join("scripts/p5_read.sh");
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("p5_read");
    let _ = fs::remove_dir_all(&base);
    let (bin, out) = (base.join("bin"), base.join("out"));
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&out).unwrap();
    fs::write(bin.join("curl"), "#!/bin/sh\necho '{\"result\":{\"sequence\":6318800}}'\n").unwrap();
    // FAIL_ON names the one read to break; MODE says how.
    fs::write(bin.join("stellar"), r#"#!/bin/bash
args="$*"
broken() { [ -n "$FAIL_ON" ] && [[ $args == *"$FAIL_ON"* ]]; }
if [ "$1 $2" = "contract fetch" ]; then
  out=${@: -1}
  if broken; then [ "$MODE" = error ] && exit 1; : > "$out"; exit 0; fi
  printf 'wasm' > "$out"; exit 0
fi
if broken; then
  case $MODE in error) echo "network timeout" >&2; exit 1;; empty) exit 0;; garbage) echo '"n/a"'; exit 0;; esac
fi
case $args in
  *" version") echo 2;;
  *" admin") echo '"GDG7PG56ETCLGRPY2OR647KTCR4ZZKUCVZ253ICBEHZ4DOPNKKSQ2VXG"';;
  *"--who"*) echo '"0"';;
  *) echo '"700"';;
esac
"#).unwrap();
    for f in ["curl", "stellar"] {
        assert!(Command::new("chmod").arg("+x").arg(bin.join(f)).status().unwrap().success());
    }
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let go = |name: &str, fail_on: &str, mode: &str| {
        let file = out.join(name);
        let r = Command::new("bash").arg(&script).arg(&file).env("PATH", &path)
            .env("FAIL_ON", fail_on).env("MODE", mode).output().unwrap();
        (r.status.code().unwrap_or(-1), file, String::from_utf8_lossy(&r.stderr).to_string())
    };
    let (code, file, err) = go("ok.txt", "", "");
    assert_eq!(code, 0, "{err}");
    let text = fs::read_to_string(&file).unwrap();
    for line in ["latest_ledger=6318800\n", "vault.version=2\n", "vault.alice=0\n", "vault.bob=0\n", "vault.liabilities=700\n"] {
        assert!(text.contains(line), "{line} in {text}");
    }
    assert_eq!(go("ok.txt", "", "").0, 2, "an existing file is never overwritten");
    let cases = [("liabilities", "error"), ("liabilities", "empty"), ("--who", "garbage"), ("admin", "empty"), ("fetch", "error"), ("fetch", "empty")];
    for (fail_on, mode) in cases {
        let name = format!("bad_{}_{mode}.txt", fail_on.trim_start_matches('-'));
        let (code, file, err) = go(&name, fail_on, mode);
        println!("{fail_on} {mode}: exit {code}: {}", err.trim());
        assert_ne!(code, 0, "{fail_on} {mode}");
        assert!(!file.exists(), "{fail_on} {mode}: no partial output");
    }
}
