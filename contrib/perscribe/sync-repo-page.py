#!/usr/bin/env python3
"""Makes the repository's GitHub page match .github/repo-page.json: the About
box (description, website, topics) and the settings listed there. It changes
only what differs. Only the standard library and the gh CLI.

    python contrib/perscribe/sync-repo-page.py --dry-run
    python contrib/perscribe/sync-repo-page.py

The token needs admin rights on the repository: gh's own login does, the
workflow's GITHUB_TOKEN does not. Used by local-files-repo-page.yml
(RELEASING.md, "The repository page").
"""

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

REPOSITORY = "perscribe/spotifast-local-files"
CONFIG = Path(__file__).resolve().parents[2] / ".github" / "repo-page.json"
# The settings this may change. Anything else, such as visibility, is left to a
# person on purpose.
SETTINGS = {
    "has_issues",
    "has_wiki",
    "has_projects",
    "has_discussions",
    "allow_squash_merge",
    "allow_rebase_merge",
    "allow_merge_commit",
    "allow_auto_merge",
    "allow_update_branch",
    "delete_branch_on_merge",
    "web_commit_signoff_required",
}
KEYS = {"description", "homepage", "topics", "settings", "private_vulnerability_reporting"}
# GitHub's own rules for topics.
TOPIC = re.compile(r"[a-z0-9][a-z0-9-]{0,49}")
MAX_TOPICS = 20
MAX_DESCRIPTION = 350


class Failure(Exception):
    """A reason to stop, worded for the person who reads the log."""


def load(path):
    """The wanted page, checked before anything is sent."""
    try:
        wanted = json.loads(Path(path).read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        raise Failure(f"Cannot read {path}: {error}") from None
    problems = []
    if not isinstance(wanted, dict):
        raise Failure(f"{path} must hold one JSON object.")
    for key in sorted(set(wanted) - KEYS):
        problems.append(f"unknown key '{key}' (known: {', '.join(sorted(KEYS))})")
    for key in ("description", "homepage"):
        if key in wanted and not isinstance(wanted[key], str):
            problems.append(f"'{key}' must be text")
    if len(wanted.get("description") or "") > MAX_DESCRIPTION:
        problems.append(f"the description is longer than {MAX_DESCRIPTION} characters")
    if wanted.get("homepage") and not wanted["homepage"].startswith("https://"):
        problems.append("the homepage must start with https://, or be empty")
    topics = wanted.get("topics", [])
    if not isinstance(topics, list):
        problems.append("'topics' must be a list")
        topics = []
    if len(topics) > MAX_TOPICS:
        problems.append(f"{len(topics)} topics, GitHub allows {MAX_TOPICS}")
    for topic in topics:
        if not isinstance(topic, str) or not TOPIC.fullmatch(topic):
            problems.append(f"topic {topic!r}: lowercase letters, digits and hyphens, at most 50")
    if len(set(topics)) != len(topics):
        problems.append("a topic is listed twice")
    settings = wanted.get("settings", {})
    if not isinstance(settings, dict):
        problems.append("'settings' must be an object")
        settings = {}
    for key, value in settings.items():
        if key not in SETTINGS:
            problems.append(f"setting '{key}' is not one this script changes ({', '.join(sorted(SETTINGS))})")
        elif not isinstance(value, bool):
            problems.append(f"setting '{key}' must be true or false")
    reporting = wanted.get("private_vulnerability_reporting")
    if reporting is not None and not isinstance(reporting, bool):
        problems.append("'private_vulnerability_reporting' must be true or false")
    if problems:
        raise Failure(f"{path} is not valid:\n" + "\n".join(f"  - {p}" for p in problems))
    return wanted


def gh(method, endpoint, body=None, missing_ok=False):
    """One call to the GitHub API through gh. None for a 404 when missing_ok."""
    command = ["gh", "api", "--method", method, endpoint, "-H", "Accept: application/vnd.github+json"]
    if body is not None:
        command += ["--input", "-"]
    try:
        result = subprocess.run(
            command,
            input=None if body is None else json.dumps(body).encode(),
            capture_output=True,
        )
    except FileNotFoundError:
        raise Failure("The gh command is not installed: https://cli.github.com") from None
    out = result.stdout.decode("utf-8", "replace")
    if result.returncode:
        err = result.stderr.decode("utf-8", "replace").strip()
        if missing_ok and "HTTP 404" in err:
            return None
        raise Failure(f"gh api --method {method} {endpoint} failed: {err or out.strip()}")
    return json.loads(out) if out.strip() else {}


def live_page(repository):
    """What GitHub shows now. Private vulnerability reporting is None when
    GitHub does not say, which it does not for a private repository."""
    repo = gh("GET", f"repos/{repository}")
    reporting = gh("GET", f"repos/{repository}/private-vulnerability-reporting", missing_ok=True)
    return repo, None if reporting is None else bool(reporting.get("enabled"))


def show(value):
    """A value as it is written in the JSON file."""
    return json.dumps(value, ensure_ascii=False)


def plan(wanted, repo, reporting):
    """The changes: the body for PATCH /repos, the new topics or None, the
    vulnerability reporting switch or None, and lines that describe them."""
    patch, lines = {}, []
    for key in ("description", "homepage"):
        if key in wanted and (repo.get(key) or "") != wanted[key]:
            patch[key] = wanted[key]
            lines.append(f"{key}: {show(repo.get(key) or '')} -> {show(wanted[key])}")
    for key, value in sorted(wanted.get("settings", {}).items()):
        if repo.get(key) != value:
            patch[key] = value
            lines.append(f"{key}: {show(repo.get(key))} -> {show(value)}")
    topics = None
    if "topics" in wanted and sorted(repo.get("topics") or []) != sorted(wanted["topics"]):
        topics = wanted["topics"]
        now = set(repo.get("topics") or [])
        added = [t for t in topics if t not in now]
        removed = sorted(now - set(topics))
        lines.append(
            "topics: "
            + ", ".join([f"+{t}" for t in added] + [f"-{t}" for t in removed])
        )
    switch = None
    want = wanted.get("private_vulnerability_reporting")
    if want is not None:
        if reporting is None:
            if repo.get("private"):
                lines.append(
                    "private_vulnerability_reporting: skipped, GitHub offers it only for public"
                    " repositories. It is set on the first run after the repository is public."
                )
            else:
                switch = want
                lines.append(f"private_vulnerability_reporting: unknown -> {show(want)}")
        elif reporting != want:
            switch = want
            lines.append(f"private_vulnerability_reporting: {show(reporting)} -> {show(want)}")
    return patch, topics, switch, lines


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--repo", default=REPOSITORY, help=f"owner/name, {REPOSITORY} by default")
    parser.add_argument("--config", default=CONFIG, type=Path, help="the JSON file, .github/repo-page.json by default")
    parser.add_argument("--dry-run", action="store_true", help="print what would change and change nothing")
    arguments = parser.parse_args(argv)
    try:
        wanted = load(arguments.config)
        repo, reporting = live_page(arguments.repo)
        patch, topics, switch, lines = plan(wanted, repo, reporting)
        changes = bool(patch) or topics is not None or switch is not None
        print(f"{arguments.repo}: {'differs from' if changes else 'matches'} {arguments.config.name}")
        for line in lines:
            print(f"  {line}")
        if arguments.dry_run:
            if changes:
                print("Dry run: nothing was changed.")
            return 0
        if patch:
            gh("PATCH", f"repos/{arguments.repo}", patch)
            print(f"Updated {', '.join(sorted(patch))}.")
        if topics is not None:
            gh("PUT", f"repos/{arguments.repo}/topics", {"names": topics})
            print("Updated the topics.")
        if switch is not None:
            gh("PUT" if switch else "DELETE", f"repos/{arguments.repo}/private-vulnerability-reporting")
            print(f"Turned private vulnerability reporting {'on' if switch else 'off'}.")
        return 0
    except Failure as error:
        print(f"error: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
