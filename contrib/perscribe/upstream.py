#!/usr/bin/env python3
"""Brings a new upstream Spotifast release into this fork.

Used by .github/workflows/local-files-upstream.yml, and by update-upstream.ps1
for a merge by hand. OURS below lists what a merge never takes from upstream.

  upstream.py look      which upstream release to merge now, if any
  upstream.py merge     merge it into the checked out branch, by the rules
  upstream.py bump      next patch version, release notes and changelog
  upstream.py verify    fail if the recorded upstream release is not an ancestor
  upstream.py propose   push the branch and open a pull request
  upstream.py report    open, update or close the one issue

Nothing from the merged tree is ever run here. Tag names and file names from
upstream are untrusted: tags must match common.STABLE, and other names reach
GitHub only inside code spans.
"""

import argparse
import json
import os
import re
import sys
import tempfile
import tomllib
from datetime import datetime, timezone
from pathlib import Path

sys.dont_write_bytecode = True
from common import (  # noqa: E402
    BASE, PACKAGE, TAG_SPACE, TARGET, UPSTREAM, UPSTREAM_URL, Failure, automatic, edit, exists, gh, git,
    is_ancestor, names, number, output, package_version, recorded_base, run, show, text, verify_base,
)

BOT = "github-actions[bot]"
BOT_EMAIL = "41898282+github-actions[bot]@users.noreply.github.com"

# Days a release must have been out before it is taken, so that upstream or its
# users can find and withdraw a bad one first.
WAIT_DAYS = 2

# Always ours, whatever upstream does. What we do not have under these paths is
# dropped when upstream adds it: its workflows, bots and funding links belong to
# its own accounts. From 1.0.0 on, upstream's release notes would take the
# place of ours.
OURS = re.compile(
    r"\.github/.*|contrib/perscribe/.*|packaging/winget/.*"
    r"|packaging/release-notes/v[1-9].*"
    r"|README\.md|CONTRIBUTING\.md|CHANGELOG\.md|RELEASING\.md"
    r"|install\.ps1|packaging/test-install-ps1\.py|packaging/sign-checksums\.sh"
    r"|assets/update-public-key\.hex|renovate\.json5?|\.renovaterc.*",
    re.DOTALL,
)
# What makes Windows see an update of this app, and not another program.
INSTALLER = "packaging/windows/spotifast.wxs"
IDENTITY = re.compile(
    r"<\?define (?:Identity|DisplayName|LinkScheme|UpstreamIdentity|UpgradeCode"
    r"|ProgramComponent|InstallerKey) = .*?\?>|Manufacturer=\"[^\"]*\"|Scope=\"[^\"]*\""
)
# Upstream changes here matter for every installed copy, so they are listed.
WATCHED = (
    ("src/updates.rs", "how the app updates itself"),
    ("packaging/windows/", "the Windows installer"),
    ("build.rs", "code that runs during the build"),
    ("assets/update-public-key.hex", "the signing key (ours was kept)"),
    (".github/workflows/", "its workflows (ours were kept; carry over what applies to Windows)"),
)


def code(name):
    """An untrusted name as a Markdown code span that it cannot leave."""
    clean = "".join(c if c.isprintable() and c != "`" else "?" for c in name)
    return f"`{clean[:200]}`"


def notes_link(tag):
    return f"{UPSTREAM_URL}/releases/tag/{tag}"


# --- which release -----------------------------------------------------------


def wait_days(setting):
    """The UPSTREAM_WAIT_DAYS repository variable, or the default when it is
    unset or not a whole number."""
    setting = setting.strip()
    if not re.fullmatch("[0-9]+", setting):
        return WAIT_DAYS
    return int(setting) if len(setting) < 10 else 10**9


def has_waited(release, days, now):
    """Whether it was published at least `days` ago. No readable date: no."""
    try:
        published = datetime.strptime(release.get("published_at") or "", "%Y-%m-%dT%H:%M:%SZ")
    except ValueError:
        return False
    return (now - published.replace(tzinfo=timezone.utc)).total_seconds() >= days * 86400


def newest_to_merge(stable, ready, head="HEAD"):
    """(newest of `ready` to merge or None, newest of `stable` that `head` holds).

    A release older than one already merged, such as a late fix to an old
    version, is not an update.
    """
    known = [tag for tag in sorted(set(stable), key=number) if exists(f"{TAG_SPACE}/{tag}^{{commit}}")]
    held = [tag for tag in known if is_ancestor(f"{TAG_SPACE}/{tag}", head)]
    if not held:
        raise Failure(
            "This branch holds no upstream release, so there is nothing to merge onto."
            " A squashed or shallow history looks like this."
        )
    newer = [tag for tag in known if tag in ready and number(tag) > number(held[-1])]
    return (newer[-1] if newer else None), held[-1]


MARKER = re.compile(
    r"<!-- upstream-update tag=(\S+) kind=(\S+) main=([0-9a-f]+) upstream=([0-9a-f]+) key=(yes|no) -->"
)


def marker(tag, kind, main, upstream, key):
    return f"<!-- upstream-update tag={tag} kind={kind} main={main} upstream={upstream} key={key} -->"


def bot_issues(repository):
    """This workflow's issues as (issue, marker). Anyone can write an issue in
    a public repository, so only the bot's own count."""
    found = []
    for issue in gh(f"repos/{repository}/issues?state=all&per_page=100", pages=True):
        if "pull_request" in issue or issue["user"]["login"] != BOT:
            continue
        if match := MARKER.search(issue.get("body") or ""):
            found.append((issue, match.groups()))
    return found


def pulls(repository, query):
    """Pull requests from branches of this repository; forks do not count."""
    return [
        pull
        for pull in gh(f"repos/{repository}/pulls?{query}&per_page=100", pages=True)
        if (pull["head"].get("repo") or {}).get("full_name") == repository
    ]


def handled(repository, tag, main, upstream, key, manual):
    """Why nothing needs doing for `tag`, or None."""
    owner = repository.split("/")[0]
    for pull in pulls(repository, f"state=all&head={owner}:update/{tag}"):
        if pull["head"]["ref"] == f"update/{tag}":
            return f"Pull request #{pull['number']} for {tag} exists already."
    branch = f"refs/remotes/origin/update/{tag}"
    if exists(branch) and text("log", "-1", "--format=%ce", branch) != BOT_EMAIL:
        return f"Someone is working on the branch update/{tag}."
    for issue, (about, kind, *state) in bot_issues(repository):
        if about != tag:
            continue
        if issue["state"] == "closed":
            return f"Issue #{issue['number']} for {tag} was closed. Reopen it to try again."
        if manual:
            continue
        if kind == "ready" and state[1] == upstream:
            return f"Issue #{issue['number']} says {tag} is ready."
        if state == [main, upstream, key]:
            return f"Issue #{issue['number']} covers {tag}, and nothing changed since."
    return None


def look(args):
    stable = {
        release["tag_name"]: release
        for release in gh(f"repos/{UPSTREAM}/releases?per_page=100")
        if not release["draft"] and not release["prerelease"] and number(release["tag_name"])
    }
    days, now = wait_days(args.wait_days), datetime.now(timezone.utc)
    ready = {tag for tag, release in stable.items() if args.now or has_waited(release, days, now)}
    git("fetch", "--no-tags", "--quiet", args.upstream_url, f"+refs/tags/v*:{TAG_SPACE}/v*")
    tag, held = newest_to_merge(stable, ready)
    for waiting in sorted(set(stable) - ready, key=number):
        if number(waiting) > number(tag or held):
            print(f"Spotifast {waiting} waits until it has been out for {days} days.")
    if tag is None and any(number(other) > number(held) for other in stable):
        return output(action="none")
    if tag is None:
        print(f"Up to date: main holds Spotifast {held}.")
        return output(action="none")
    version = package_version("HEAD")
    if not exists(f"refs/tags/v{version}"):
        # Otherwise the update would carry out a version nobody has released,
        # under notes that do not mention it.
        print(f"Spotifast {tag} waits: version {version} on main is not published yet.")
        return output(action="none")
    main = text("rev-parse", "HEAD")
    upstream = text("rev-parse", f"{TAG_SPACE}/{tag}^{{commit}}")
    if reason := handled(args.repository, tag, main, upstream, args.key, args.manual):
        print(reason)
        return output(action="none")
    auto = "true" if automatic(args.switch) else "false"
    output(action="merge", tag=tag, held=held, upstream=upstream, main=main, auto=auto)


# --- the merge ---------------------------------------------------------------


def with_version(path, content, version):
    """Cargo.toml or Cargo.lock with this package's version replaced."""
    if path == "Cargo.toml":
        pattern = r'(?m)(^\[package\]\n(?:(?!\[).*\n)*?version = ")[^"\n]*(")'
    else:
        pattern = r'(?m)(^name = "spotifast"\nversion = ")[^"\n]*(")'
    new, count = re.subn(pattern, lambda m: m[1] + version + m[2], content, count=1)
    if count != 1:
        raise Failure(f"{path} does not name this package's version where expected")
    return new


def unmerged():
    return names("diff", "--name-only", "--diff-filter=U", "-z")


def merge_version_file(path, version):
    """Merges again as if every side had our version. Both sides always change
    that line, so a plain merge always conflicts there. Other conflicts stay."""
    stages = []
    for stage in "123":
        blob = git("show", f":{stage}:{path}", check=False)
        if blob.returncode:
            return
        stages.append(with_version(path, blob.stdout.decode("utf-8"), version))
    with tempfile.TemporaryDirectory() as folder:
        files = []
        for name, content in zip(("base", "ours", "theirs"), stages):
            files.append(Path(folder, name))
            files[-1].write_bytes(content.encode("utf-8"))
        merged = git(
            "merge-file", "-p", "-L", "ours", "-L", "base", "-L", "upstream",
            str(files[1]), str(files[0]), str(files[2]), check=False,
        )
    if merged.returncode > 127:
        raise Failure(f"git merge-file failed on {path}")
    Path(path).write_bytes(merged.stdout)
    if merged.returncode == 0:
        git("add", "--", path)


def keep_ours():
    ours = {name for name in names("ls-tree", "-r", "-z", "--name-only", "HEAD") if OURS.fullmatch(name)}
    now = {name for name in names("ls-files", "-z") if OURS.fullmatch(name)}

    def on(files, *command):
        if files:
            git(*command, "--pathspec-from-file=-", "--pathspec-file-nul",
                data="\0".join(sorted(files)).encode("utf-8", "surrogateescape"),
                env={"GIT_LITERAL_PATHSPECS": "1"})

    on(now - ours, "rm", "-q", "-f", "--ignore-unmatch")
    on(ours, "checkout", "HEAD")


def broken_rules():
    """Files that merged cleanly and yet lost something that must stay ours."""
    broken = []
    old = tomllib.loads(show("HEAD", "Cargo.toml"))["package"]
    try:
        new = tomllib.loads(show("", "Cargo.toml"))["package"]
        if any(old.get(key) != new.get(key) for key in ("name", "version", "repository")):
            broken.append("Cargo.toml")
    except (tomllib.TOMLDecodeError, KeyError):
        broken.append("Cargo.toml")
    after = git("show", f":{INSTALLER}", check=False).stdout.decode("utf-8", "replace")
    if IDENTITY.findall(show("HEAD", INSTALLER)) != IDENTITY.findall(after):
        broken.append(INSTALLER)
    return broken


def merge_here(tag, commit):
    """Merges into the checked out branch. Returns (conflicts, broken rules)
    and commits only when both are empty."""
    if text("status", "--porcelain", "--untracked-files=no"):
        raise Failure("The working tree has changes.")
    version = package_version("HEAD")
    merged = git("merge", "--no-ff", "--no-commit", commit, check=False)
    if not exists("MERGE_HEAD"):
        raise Failure("git merge did not start: " + merged.stderr.decode(errors="replace").strip())
    keep_ours()
    for path in ("Cargo.toml", "Cargo.lock"):
        if path in unmerged():
            merge_version_file(path, version)
    Path(BASE).write_text(f"{tag} {commit}\n", encoding="utf-8", newline="\n")
    git("add", "--", BASE)
    conflicts = unmerged()
    broken = [] if conflicts else broken_rules()
    if not conflicts and not broken:
        git("commit", "--quiet", "--no-verify", "-m", f"Merge upstream {tag}")
    return conflicts, broken


def merge(args):
    if number(args.tag) is None:
        raise Failure("That is not a stable release tag.")
    commit = text("rev-parse", "--verify", f"{args.commit or f'{TAG_SPACE}/{args.tag}'}^{{commit}}")
    if args.dry_run:
        # The same merge in a throwaway worktree.
        home = os.getcwd()
        with tempfile.TemporaryDirectory() as folder:
            tree = os.path.join(folder, "merge")
            git("worktree", "add", "--quiet", "--detach", tree, "HEAD")
            try:
                os.chdir(tree)
                conflicts, broken = merge_here(args.tag, commit)
            finally:
                os.chdir(home)
                git("worktree", "remove", "--force", tree, check=False)
    else:
        conflicts, broken = merge_here(args.tag, commit)
    result = "conflict" if conflicts else "identity" if broken else "clean"
    if args.for_workflow:
        output(result=result, files=json.dumps((conflicts or broken)[:100]))
        return 0
    for name in conflicts:
        print(f"  {name!r} conflicts")
    for name in broken:
        print(f"  {name!r} lost the fork's version, repository or installer identity")
    if result == "clean":
        print(f"{args.tag} merges cleanly.")
    return 0 if result == "clean" else 2


# --- version and notes -------------------------------------------------------


def next_patch(version):
    match = re.fullmatch(r"([0-9]+)\.([0-9]+)\.([0-9]+)", version)
    if not match:
        raise Failure(f"main is at {version}, a pre-release. Finish or drop it first.")
    return f"{match[1]}.{match[2]}.{int(match[3]) + 1}"


NOTES = """\
Spotifast Local Files {version} brings in Spotifast {upstream}.

This is an unofficial modification of [Spotifast](https://github.com/crmne/spotifast) by Carmine Paolino. It is not affiliated with or endorsed by Spotify or the Spotifast project. Report problems with it [here](https://github.com/{repository}/issues), not to Spotifast.

**Download:** [Windows installer]({files}.msi) · [Portable ZIP]({files}.zip)

## New

{new}

## Thanks

Thanks to Carmine Paolino and everyone who contributes to [Spotifast](https://github.com/crmne/spotifast), which this is built on.

**Every change:** [v{old}...v{version}](https://github.com/{repository}/compare/v{old}...v{version})
"""


def bump(args):
    """Expects the merge commit as HEAD, and commits on top of it."""
    tag, _ = recorded_base()
    if number(args.held) is None:
        raise Failure("--held is not a stable release tag")
    old = package_version("HEAD")
    version = next_patch(old)
    for path in ("Cargo.toml", "Cargo.lock"):
        edit(path, lambda content, path=path: with_version(path, content, version))
    # Every stable release between the old base and the new one.
    tags = (ref.removeprefix(f"{TAG_SPACE}/") for ref in text("for-each-ref", "--format=%(refname)", TAG_SPACE).split())
    brought = [t for t in tags if number(t) and number(args.held) < number(t) <= number(tag)]
    brought = sorted(set(brought) | {tag}, key=number, reverse=True)
    new = [f"- **Everything new in Spotifast {t[1:]}.** See its [release notes]({notes_link(t)})." for t in brought]
    # What we pushed ourselves since the last release goes out too.
    released = f"refs/tags/v{old}"
    if exists(released) and text("rev-list", "--count", "--first-parent", f"{released}..HEAD^") != "0":
        new.append("- **Changes to this version itself** since the last release. The link at the end lists them.")
    notes = Path(f"packaging/release-notes/v{version}.md")
    if notes.exists():
        raise Failure(f"{notes.as_posix()} exists already")
    files = f"https://github.com/{args.repository}/releases/download/v{version}/{PACKAGE}-v{version}-{TARGET}"
    notes.write_text(
        NOTES.format(old=old, version=version, upstream=tag[1:], repository=args.repository, files=files,
                     new="\n".join(new)),
        encoding="utf-8", newline="\n",
    )
    entry = (
        f"## {version}\n\nUpdated to Spotifast {tag[1:]}. What changed there is in its\n"
        f"[release notes]({notes_link(tag)}).\n\n"
    )

    def add_entry(content):
        head, mark, rest = content.partition("\n## ")
        return f"{head}\n{entry}## {rest}" if mark else f"{content.rstrip()}\n\n{entry.rstrip()}\n"

    edit("CHANGELOG.md", add_entry)
    # A README that stopped saying this is no reason to stop an update.
    edit("README.md", lambda content: re.sub(
        r"(\bis based on (?:Spotifast )?)[0-9]+\.[0-9]+\.[0-9]+", lambda m: m[1] + tag[1:], content))
    git("add", "--", "Cargo.toml", "Cargo.lock", "CHANGELOG.md", "README.md", notes.as_posix())
    message = ["-m", f"Release {version} on Spotifast {tag[1:]}"]
    if args.for_workflow:
        # It reaches main only after the checks passed on this very commit, so
        # they need not run there again. Merging a pull request makes a new
        # commit without this mark, and that one is checked.
        message += ["-m", "[skip ci]"]
    git("commit", "--quiet", "--no-verify", *message)
    output(version=version, head=text("rev-parse", "HEAD"))


def verify(args):
    print(f"Built on Spotifast {verify_base()}, which is in the history.")


# --- GitHub ------------------------------------------------------------------


def worth_a_look(held, upstream):
    changed = names("diff", "--name-only", "-z", f"{TAG_SPACE}/{held}", upstream)
    return [
        f"- {about}: " + ", ".join(code(name) for name in hits[:8]) + (" and more" if len(hits) > 8 else "")
        for prefix, about in WATCHED
        if (hits := [name for name in changed if name.startswith(prefix)])
    ]


def summary(args):
    """What a run is about to do, for its page in Actions."""
    lines = [f"Spotifast {args.tag[1:]} merges without conflicts and becomes version {args.version}.", ""]
    if look_at := worth_a_look(args.held, args.upstream):
        lines += ["Upstream changed these, which matter for every user:", "", *look_at]
    print("\n".join(lines))


def pull_body(args):
    body = [
        f"Spotifast {args.tag[1:]} is out ([what changed]({notes_link(args.tag)})). This brings it into"
        f" Spotifast Local Files and makes it version {args.version}. It merged without conflicts, and"
        f" [every check passed]({args.run}).",
        "",
        "**To approve, press Merge pull request.** If the button says Squash or Rebase, choose"
        " **Create a merge commit** from its menu first. The other two lose Spotifast's history, and the"
        " next update would fail.",
        "",
        f"After that a draft release {args.version} appears under Releases. Nobody gets it until you press"
        " **Publish release** there.",
        "",
        "To skip this version, close this pull request. GitHub may offer to run the checks again here;"
        " they already ran, so that is not needed.",
    ]
    if look_at := worth_a_look(args.held, args.upstream):
        body += ["", "### Worth a look", "", "Upstream changed these, which matter for every user:", "", *look_at]
    return "\n".join(body) + "\n"


def close_issues(repository, why):
    for issue, _ in bot_issues(repository):
        if issue["state"] == "open":
            path = f"repos/{repository}/issues/{issue['number']}"
            gh(f"{path}/comments", "POST", {"body": why})
            gh(path, "PATCH", {"state": "closed"})


def close_older_pulls(repository, keep, why):
    for pull in pulls(repository, "state=open"):
        if pull["number"] != keep and pull["user"]["login"] == BOT and pull["head"]["ref"].startswith("update/"):
            gh(f"repos/{repository}/issues/{pull['number']}/comments", "POST", {"body": why})
            gh(f"repos/{repository}/pulls/{pull['number']}", "PATCH", {"state": "closed"})


def propose(args):
    repository, branch = args.repository, f"update/{args.tag}"
    if number(args.tag) is None or not re.fullmatch("[0-9a-f]{40}", args.head):
        raise Failure("Bad tag or commit")
    # The commit the checks ran on: its id covers every byte.
    git("fetch", "--no-tags", "--quiet", args.bundle, f"+refs/heads/{branch}:refs/update/head")
    if text("rev-parse", "refs/update/head") != args.head:
        raise Failure("The bundle does not hold the commit that was checked")
    if git("diff", "--quiet", args.main, args.head, "--", ".github", check=False).returncode:
        raise Failure("The update changes .github, which it never may")
    old = git("rev-parse", "-q", "--verify", f"refs/remotes/origin/{branch}", check=False).stdout.decode().strip()
    # An empty lease means the branch must not exist.
    git("push", f"--force-with-lease=refs/heads/{branch}:{old}", "origin", f"{args.head}:refs/heads/{branch}")
    pull = gh(f"repos/{repository}/pulls", "POST", {
        "title": f"Update to Spotifast {args.tag[1:]} (release {args.version})",
        "head": branch, "base": "main", "body": pull_body(args),
    })["number"]
    gh(f"repos/{repository}/issues/{pull}/assignees", "POST", {"assignees": [repository.split("/")[0]]})
    close_issues(repository, f"This now merges cleanly: #{pull}.")
    close_older_pulls(repository, pull, f"Replaced by #{pull}, which includes this.")


BY_HAND = """\
ask Claude to merge it: "Merge Spotifast {tag} into the local files fork with `contrib/perscribe/update-upstream.ps1`, and follow `contrib/perscribe/README.md`". The result must reach `main` as a real merge, not a squash."""
SETTINGS = "`RELEASING.md`, \"One-time GitHub settings\""
AGAIN = "run the **Upstream** workflow again (Actions, Upstream, Run workflow)"


def branch_at(repository, branch):
    """The commit a branch is at on GitHub, or None."""
    for ref in gh(f"repos/{repository}/git/matching-refs/heads/{branch}"):
        if ref["ref"] == f"refs/heads/{branch}":
            return ref["object"]["sha"]
    return None


def failed_steps(repository, run_id):
    """What failed in this run. The names come from our own workflow files."""
    bad = ("failure", "timed_out", "cancelled")
    found = []
    for job in gh(f"repos/{repository}/actions/runs/{run_id}/jobs?per_page=100")["jobs"]:
        if job["conclusion"] in bad:
            steps = [code(step["name"]) for step in job.get("steps") or [] if step["conclusion"] in bad]
            found.append(f"- {code(job['name'])}: " + (", ".join(steps) or "did not finish"))
    return found


def explain(args):
    """(kind, what happened, what to do)."""
    files = [f"- {code(name)}" for name in json.loads(args.files or "[]")]
    log = f"[the log]({args.run})"
    ask = BY_HAND.format(tag=args.tag)
    if args.merge == "conflict":
        return "conflict", "\n".join(["It does not merge by itself. These files conflict:", "", *files]), ask
    if args.merge == "identity":
        return "identity", "\n".join([
            "It merges, but changes something that must stay this app's own (its version, its repository or"
            " how Windows recognises its installer) in:", "", *files]), ask
    if not args.head:
        steps = failed_steps(args.repository, args.run_id)
        return "error", "\n".join([f"The merge stopped with an error. See {log}.", "", *steps]), ask
    if args.key == "no":
        return "key", (
            "It merges without conflicts. It was not tested, because this repository has no"
            " `UPSTREAM_PUSH_KEY` yet, and the result cannot reach `main` without it."
        ), f"add that key once ({SETTINGS}) and {AGAIN}. Or {ask}"
    if branch_at(args.repository, "main") == args.head:
        steps = failed_steps(args.repository, args.run_id)
        return "publish", "\n".join([
            f"It passed every check and is on `main` as version {args.version}, but publishing the release"
            f" failed. See {log}.", "", *steps]), (
            "open the log and press **Re-run failed jobs**. If it fails again, ask Claude to look into it.")
    if branch_at(args.repository, f"update/{args.tag}") == args.head:
        link = f"https://github.com/{args.repository}/compare/main...update/{args.tag}?expand=1"
        return "ready", (
            f"It merges without conflicts and [every check passed]({args.run}). It is on the branch"
            f" `update/{args.tag}` as version {args.version}, but GitHub did not let the workflow open a pull request."
        ), (
            f"[open the pull request]({link}), press **Create pull request**, then **Merge pull request** with"
            " **Create a merge commit**. A draft release follows by itself. To have the next one opened for"
            f" you, allow it once ({SETTINGS})."
        )
    steps = failed_steps(args.repository, args.run_id)
    return "checks", "\n".join([
        f"It merges without conflicts, but a later step failed. See {log}.", "", *steps]), (
        f"{ask}\n\nIf the log shows only a network or GitHub problem, {AGAIN} instead. If it shows a push that"
        f" GitHub refused, check the deploy key ({SETTINGS}).")


def report(args):
    repository = args.repository
    if number(args.tag) is None or number(args.held) is None:
        raise Failure("Bad tag")
    if args.outcome == "published":
        close_issues(repository, f"Published in version {args.version}.")
        return close_older_pulls(repository, None, f"Version {args.version} is published and includes this.")
    kind, happened, todo = explain(args)
    title = f"Spotifast {args.tag[1:]} needs a hand"
    if kind == "ready":
        title = f"Spotifast {args.tag[1:]} is ready to merge"
    body = "\n\n".join([
        f"Spotifast {args.tag[1:]} is out ([what changed]({notes_link(args.tag)})). Nothing was published:"
        " people keep the last release.",
        happened,
        f"### What to do\n\n{todo[0].upper()}{todo[1:]}",
        "To skip this version, close this issue. Once the version is in `main`, close it too.",
        marker(args.tag, kind, args.main, args.upstream, args.key),
    ]) + "\n"
    current = [(issue, state) for issue, state in bot_issues(repository) if issue["state"] == "open"]
    if not current:
        issue = gh(f"repos/{repository}/issues", "POST", {
            "title": title, "body": body, "assignees": [repository.split("/")[0]],
        })["number"]
        return print(f"Opened #{issue}")
    issue, (old_tag, old_kind, *_) = current[0]
    path = f"repos/{repository}/issues/{issue['number']}"
    gh(path, "PATCH", {"title": title, "body": body})
    # Editing notifies nobody, so say when there is news.
    if (old_tag, old_kind) != (args.tag, kind):
        news = f"Spotifast {args.tag[1:]} is out" if old_tag != args.tag else "The result is different now"
        gh(f"{path}/comments", "POST", {"body": f"{news}. The text at the top is up to date."})
    print(f"Updated #{issue['number']}")


def main(arguments=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    commands = parser.add_subparsers(dest="command", required=True)

    def command(function, *options):
        sub = commands.add_parser(function.__name__)
        sub.set_defaults(function=function)
        for option in options:
            sub.add_argument(f"--{option.rstrip('?')}", required=not option.endswith("?"), default="")
        return sub

    sub = command(look, "repository", "key", "switch?")
    sub.add_argument("--manual", action="store_true")
    sub.add_argument("--wait-days", default="", help="the UPSTREAM_WAIT_DAYS variable")
    sub.add_argument("--now", action="store_true", help="take a release however new it is")
    sub.add_argument("--upstream-url", default=UPSTREAM_URL)
    sub = command(merge, "tag", "commit?")
    sub.add_argument("--dry-run", action="store_true")
    sub.add_argument("--for-workflow", action="store_true", help="exit 0 on a conflict; the outputs tell")
    command(bump, "held", "repository").add_argument("--for-workflow", action="store_true")
    command(verify)
    command(summary, "tag", "held", "upstream", "version")
    state = ("repository", "tag", "held", "main", "upstream", "run")
    command(propose, *state, "version", "head", "bundle")
    command(report, *state, "key", "run-id", "outcome?", "version?", "head?", "merge?", "files?")
    return run(parser, arguments)


if __name__ == "__main__":
    sys.exit(main())
