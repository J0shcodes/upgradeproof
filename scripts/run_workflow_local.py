#!/usr/bin/env python3
"""Run the `run:` steps of a GitHub workflow locally, in order, stopping at the first failure.

This is NOT GitHub Actions. It executes the shell commands of each step with bash -e, in the
given directory, with GITHUB_WORKSPACE and GITHUB_PATH set, so the commands themselves are proven
to work. `uses:` steps are not run (checkout is the directory itself); an upload step is checked
by testing that its `path:` entries exist. `if: always()` steps run even after a failure.

usage: run_workflow_local.py <workflow.yml> <dir> [KEY=VALUE ...]   (KEY=VALUE fills ${{ inputs.KEY }})
exit code: 0 if every step passed, else the exit code of the first failing step.
"""
import glob, os, re, subprocess, sys, tempfile
import yaml

wf, root = sys.argv[1], os.path.abspath(sys.argv[2])
inputs = dict(a.split("=", 1) for a in sys.argv[3:])
def subst(t): return re.sub(r"\$\{\{\s*inputs\.(\w+)\s*\}\}", lambda m: inputs[m.group(1)], str(t))

job = list(yaml.safe_load(open(wf))["jobs"].values())[0]
gp = tempfile.NamedTemporaryFile(delete=False); gp.close()
env = dict(os.environ, GITHUB_WORKSPACE=root, GITHUB_PATH=gp.name)
first_fail = 0
for step in job["steps"]:
    name = step.get("name", step.get("uses"))
    always = "always()" in str(step.get("if", ""))
    if first_fail and not always:
        print(f"SKIP  {name}"); continue
    if "run" in step:
        e = dict(env, **{k: subst(v) for k, v in step.get("env", {}).items()})
        extra = [l.strip() for l in open(gp.name) if l.strip()]
        e["PATH"] = ":".join(extra + [e["PATH"]])
        r = subprocess.run(["bash", "-eo", "pipefail", "-c", subst(step["run"])], cwd=root, env=e)
        print(f"{'PASS' if r.returncode == 0 else 'FAIL'}  {name}  (exit {r.returncode})")
        if r.returncode and not first_fail: first_fail = r.returncode
    elif str(step.get("uses", "")).startswith("actions/upload-artifact"):
        paths = [subst(p) for p in str(step["with"]["path"]).split()]
        found = {p: bool(glob.glob(os.path.join(root, p))) for p in paths}
        print(f"{'PASS' if all(found.values()) else 'FAIL'}  {name}  (paths present: {found})")
    else:
        print(f"NOTE  {name}  (not run locally)")
sys.exit(first_fail)
