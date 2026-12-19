#!/usr/bin/env python3
"""Static checks on the workflow files (E7). Exit 0 only if every rule holds."""
import re, sys, yaml
bad = []
def need(ok, msg):
    print(("PASS  " if ok else "FAIL  ") + msg)
    if not ok: bad.append(msg)

for f in ("ci", "release-gate"):
    p = f".github/workflows/{f}.yml"; text = open(p).read(); d = yaml.safe_load(text)
    need(d.get("permissions") == {"contents": "read"}, f"{f}: permissions are contents: read only")
    need("secrets." not in text, f"{f}: no secrets referenced")
    need(not re.search(r"(?m)^\s*(?!#).*(stellar (keys|contract (deploy|invoke))|--network|--source)", text), f"{f}: no deploy, invoke, network or key commands")

g = yaml.safe_load(open(".github/workflows/release-gate.yml"))
need("workflow_dispatch" in (g.get("on") or g.get(True)), "release-gate: triggered by workflow_dispatch")
steps = g["jobs"]["gate"]["steps"]
gate = [s for s in steps if s.get("name") == "Release gate"]
need(len(gate) == 1, "release-gate: exactly one step named 'Release gate'")
s = gate[0]
need("continue-on-error" not in s and "continue-on-error" not in g["jobs"]["gate"], "release-gate: no continue-on-error on the job or gate step")
need(not re.search(r"\|\||set \+e|;\s*true|\|\s*tee|\|\s*grep", s["run"]), "release-gate: gate command has no `||`, `set +e`, `; true` or pipe that could mask its exit code")
need(s["run"].strip().startswith("target/debug/upgradeproof check"), "release-gate: gate step runs the CLI directly")
up = [x for x in steps if str(x.get("uses", "")).startswith("actions/upload-artifact")]
need(len(up) == 1 and "always()" in str(up[0].get("if")), "release-gate: artefact upload runs with if: always()")
need(steps.index(up[0]) > steps.index(s), "release-gate: upload comes after the gate step")

c = yaml.safe_load(open(".github/workflows/ci.yml"))
need(set((c.get("on") or c.get(True)).keys()) >= {"push", "pull_request", "workflow_dispatch"}, "ci: runs on push, pull_request and workflow_dispatch")
need(not any("continue-on-error" in s for s in c["jobs"]["build-test"]["steps"]), "ci: no continue-on-error")
cu = [x for x in c["jobs"]["build-test"]["steps"] if str(x.get("uses", "")).startswith("actions/upload-artifact")]
need(len(cu) == 1 and "always()" in str(cu[0].get("if")), "ci: artefact upload runs with if: always()")
sys.exit(1 if bad else 0)
