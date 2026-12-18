#!/usr/bin/env python3
"""Fails when a job that calls one of this repository's reusable workflows
cannot start it: GitHub then refuses the whole run with startup_failure, which
for a scheduled workflow shows only in the nightly run.

A called workflow's jobs may not ask for more permissions than the calling job
grants, every required input and secret must be passed, and nothing may be
passed that the called workflow does not declare.

    python3 .github/scripts/check-workflow-calls.py
"""

import sys
from pathlib import Path

try:
    import yaml
except ImportError:
    sys.exit("check-workflow-calls: PyYAML is needed (python3 -m pip install pyyaml)")

ROOT = Path(__file__).resolve().parents[2]
LEVELS = {"none": 0, "read": 1, "write": 2}
# The scopes a GITHUB_TOKEN can carry, for read-all and write-all.
SCOPES = (
    "actions", "attestations", "checks", "contents", "deployments", "discussions",
    "id-token", "issues", "models", "packages", "pages", "pull-requests",
    "repository-projects", "security-events", "statuses",
)


def load(path):
    with open(path, encoding="utf-8") as f:
        doc = yaml.safe_load(f) or {}
    # PyYAML reads the bare key `on` as True.
    if True in doc and "on" not in doc:
        doc["on"] = doc.pop(True)
    return doc


def permissions(value):
    """A permissions value as {scope: level}, or None when it is not set."""
    if value is None:
        return None
    if value == "read-all":
        return {s: 1 for s in SCOPES}
    if value == "write-all":
        return {s: 2 for s in SCOPES}
    if isinstance(value, dict):
        return {k: LEVELS[v] for k, v in value.items()}
    raise ValueError(f"unknown permissions {value!r}")


def job_permissions(doc, job):
    own = permissions(job.get("permissions"))
    return own if own is not None else permissions(doc.get("permissions"))


def call_trigger(doc):
    on = doc.get("on")
    if isinstance(on, dict) and "workflow_call" in on:
        return on["workflow_call"] or {}
    if on == "workflow_call" or (isinstance(on, list) and "workflow_call" in on):
        return {}
    return None


def needed(root, path, seen=()):
    """The most every job of a called workflow asks for, nested calls included."""
    doc = load(path)
    most = {}
    for job in (doc.get("jobs") or {}).values():
        asks = job_permissions(doc, job) or {}
        uses = job.get("uses", "")
        if uses.startswith("./") and path not in seen:
            for scope, level in needed(root, root / uses, seen + (path,)).items():
                asks[scope] = max(asks.get(scope, 0), level)
        for scope, level in asks.items():
            most[scope] = max(most.get(scope, 0), level)
    return most


def check(root=ROOT):
    problems = []
    names = {v: k for k, v in LEVELS.items()}
    for path in sorted((root / ".github" / "workflows").glob("*.y*ml")):
        doc = load(path)
        for name, job in (doc.get("jobs") or {}).items():
            uses = job.get("uses", "")
            if not uses.startswith("./"):
                continue
            where = f"{path.name} job {name}"
            target = root / uses
            if not target.exists():
                problems.append(f"{where}: {uses} does not exist")
                continue
            called = load(target)
            trigger = call_trigger(called)
            if trigger is None:
                problems.append(f"{where}: {uses} has no workflow_call trigger")
                continue
            granted = job_permissions(doc, job)
            if granted is not None:
                for scope, level in sorted(needed(root, target).items()):
                    if granted.get(scope, 0) < level:
                        problems.append(
                            f"{where}: {uses} asks for {scope}: {names[level]}, "
                            f"but the job grants {names[granted.get(scope, 0)]}"
                        )
            declared = trigger.get("inputs") or {}
            given = job.get("with") or {}
            for key, spec in declared.items():
                spec = spec or {}
                if spec.get("required") and "default" not in spec and key not in given:
                    problems.append(f"{where}: required input {key} is not passed")
            for key in given:
                if key not in declared:
                    problems.append(f"{where}: {uses} has no input {key}")
            secrets = job.get("secrets")
            if secrets != "inherit":
                declared = trigger.get("secrets") or {}
                secrets = secrets or {}
                for key, spec in declared.items():
                    if (spec or {}).get("required") and key not in secrets:
                        problems.append(f"{where}: required secret {key} is not passed")
                for key in secrets:
                    if key not in declared:
                        problems.append(f"{where}: {uses} has no secret {key}")
    return problems


def main():
    problems = check()
    for problem in problems:
        print(problem)
    if problems:
        sys.exit(1)
    print("Every call to a reusable workflow can start.")


if __name__ == "__main__":
    main()
