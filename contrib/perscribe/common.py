"""What upstream.py and release.py share. Only the standard library."""

import json
import os
import re
import subprocess
import sys
import tomllib
from pathlib import Path

UPSTREAM = "crmne/spotifast"
UPSTREAM_URL = f"https://github.com/{UPSTREAM}"
# Upstream numbers its releases vX.Y.Z too, so its tags never enter refs/tags.
TAG_SPACE = "refs/upstream-tags"
# The upstream release this tree is built on: its tag and commit.
BASE = "contrib/perscribe/upstream-version"
PACKAGE = "spotifast-local-files"
TARGET = "x86_64-pc-windows-msvc"
STABLE = re.compile(r"v(0|[1-9][0-9]{0,5})\.(0|[1-9][0-9]{0,5})\.(0|[1-9][0-9]{0,5})")


class Failure(Exception):
    """A reason to stop, worded for the person who reads the log."""


def git(*arguments, check=True, data=None, env=None):
    result = subprocess.run(
        ["git", *arguments], input=data, capture_output=True, env={**os.environ, **(env or {})}
    )
    if check and result.returncode:
        raise Failure(f"git {arguments[0]}: {result.stderr.decode(errors='replace').strip()}")
    return result


def text(*arguments):
    return git(*arguments).stdout.decode("utf-8", "replace").strip()


def names(*arguments):
    out = git(*arguments).stdout.decode("utf-8", "surrogateescape")
    return [name for name in out.split("\0") if name]


def show(tree, path):
    return git("show", f"{tree}:{path}").stdout.decode("utf-8")


def exists(revision):
    return git("rev-parse", "-q", "--verify", revision, check=False).returncode == 0


def is_ancestor(commit, of):
    status = git("merge-base", "--is-ancestor", commit, of, check=False).returncode
    if status > 1:
        raise Failure(f"git cannot compare {commit} with {of}. Is the clone shallow?")
    return status == 0


def gh(path, method="GET", body=None, pages=False):
    """One GitHub API call. `pages` follows a list to its end."""
    command = ["gh", "api", "--method", method, path]
    if pages:
        command += ["--paginate", "--slurp"]
    if body is not None:
        command += ["--input", "-"]
    data = None if body is None else json.dumps(body).encode()
    result = subprocess.run(command, input=data, capture_output=True)
    if result.returncode:
        raise Failure(f"GitHub {method} {path}: {result.stderr.decode(errors='replace').strip()[:500]}")
    answer = json.loads(result.stdout or b"null")
    return [item for page in answer for item in page] if pages else answer


def output(**values):
    """Step outputs. Every value is one line, so none can add another."""
    lines = []
    for key, value in values.items():
        value = str(value)
        if "\n" in value or "\r" in value:
            raise Failure(f"The output {key} has a line break")
        lines.append(f"{key}={value}\n")
        print(f"{key}: {value}")
    if path := os.environ.get("GITHUB_OUTPUT"):
        with open(path, "a", encoding="utf-8") as file:
            file.writelines(lines)


def number(tag):
    """(0, 19, 0) for v0.19.0, None for anything that is not a stable release."""
    match = STABLE.fullmatch(tag)
    return tuple(int(part) for part in match.groups()) if match else None


def package_version(tree):
    return tomllib.loads(show(tree, "Cargo.toml"))["package"]["version"]


def recorded_base(tree="HEAD"):
    """The (tag, commit) in BASE."""
    parts = show(tree, BASE).split()
    if len(parts) != 2 or number(parts[0]) is None or not re.fullmatch("[0-9a-f]{40}", parts[1]):
        raise Failure(f"{BASE} must hold a tag and a commit")
    return parts[0], parts[1]


def verify_base(tree="HEAD"):
    """Stops when the recorded upstream release is not in the history."""
    tag, commit = recorded_base(tree)
    if not exists(f"{commit}^{{commit}}") or not is_ancestor(commit, tree):
        raise Failure(
            f"The history lost Spotifast {tag}: its commit is not an ancestor, so the next upstream merge"
            " would go wrong. This happens when an update is squashed or rebased instead of merged."
            f" Fetch upstream's tags, then repair it with: git merge -s ours {commit}"
        )
    return tag


def automatic(switch):
    """The AUTO_PUBLISH repository variable. Unset means on. Anything but a
    plain "true" means off, so a typo never publishes."""
    return switch.strip().lower() in ("", "true")


def edit(path, change):
    """Rewrites a text file and keeps its line endings."""
    raw = Path(path).read_bytes().decode("utf-8")
    new = change(raw.replace("\r\n", "\n"))
    Path(path).write_bytes((new.replace("\n", "\r\n") if "\r\n" in raw else new).encode("utf-8"))


def run(parser, arguments):
    args = parser.parse_args(arguments)
    try:
        return args.function(args) or 0
    except Failure as error:
        if os.environ.get("GITHUB_ACTIONS"):
            # A workflow command ends at the line break unless it is escaped.
            message = str(error).replace("%", "%25").replace("\r", "%0D").replace("\n", "%0A")
            print(f"::error::{message}")
        else:
            print(f"error: {error}", file=sys.stderr)
        return 1
