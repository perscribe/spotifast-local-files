#!/usr/bin/env python3
"""Tests upstream.py and release.py in throwaway repositories, with GitHub
played by FakeGitHub. It needs git and openssl, and no network.

    python contrib/perscribe/test_automation.py
"""

import base64
import contextlib
import hashlib
import importlib.util
import io
import json
import os
import re
import subprocess
import sys
import tempfile
import unittest
from datetime import datetime, timedelta, timezone
from pathlib import Path
from unittest import mock

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
import common  # noqa: E402
import release  # noqa: E402
import upstream  # noqa: E402

_spec = importlib.util.spec_from_file_location("sync_repo_page", Path(__file__).resolve().parent / "sync-repo-page.py")
sync_repo_page = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(sync_repo_page)
_spec = importlib.util.spec_from_file_location(
    "check_workflow_calls", Path(__file__).resolve().parents[2] / ".github" / "scripts" / "check-workflow-calls.py"
)
check_workflow_calls = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(check_workflow_calls)

FORK = "perscribe/spotifast-local-files"
WXS = (
    '<?define Identity = "{name}" ?>\n<?define UpgradeCode = "{{{code}}}" ?>\n'
    '<Package Manufacturer="{maker}"\n  Scope="perUser">\n{rest}</Package>\n'
)
FILLER = "".join(f"line {n}\n" for n in range(20))


def private_key(seed):
    """A throwaway Ed25519 key: PKCS#8 is this prefix and 32 bytes."""
    der = bytes.fromhex("302e020100300506032b657004220420") + seed
    return f"-----BEGIN PRIVATE KEY-----\n{base64.b64encode(der).decode()}\n-----END PRIVATE KEY-----\n"


KEY, OTHER_KEY = private_key(bytes(range(32))), private_key(bytes(32))


def run(*command, cwd=None):
    return subprocess.run(command, cwd=cwd, check=True, capture_output=True).stdout.decode().strip()


def public_key():
    der = subprocess.run(
        ["openssl", "pkey", "-pubout", "-outform", "DER"], input=KEY.encode(), check=True, capture_output=True
    ).stdout
    return der[-32:].hex()


def manifest(version, repository, dependencies='serde = "1"\n'):
    return (
        f'[package]\nname = "spotifast"\ndefault-run = "spotifast"\nversion = "{version}"\nedition = "2024"\n'
        f'license = "MIT"\ndescription = "x"\nrepository = "https://github.com/{repository}"\n\n'
        + "# filler\n" * 5 + f"[dependencies]\n{dependencies}"
    )


def lock(version, extra=""):
    return (
        f'version = 4\n\n[[package]]\nname = "serde"\nversion = "1.0.0"\n{extra}\n'
        f'[[package]]\nname = "spotifast"\nversion = "{version}"\n'
    )


def days_ago(days):
    return (datetime.now(timezone.utc) - timedelta(days=days)).strftime("%Y-%m-%dT%H:%M:%SZ")


class FakeGitHub:
    def __init__(self, origin):
        self.origin = origin
        self.upstream = []
        self.issues, self.pulls, self.comments, self.releases, self.jobs = [], [], [], [], []
        self.number = 0
        self.may_open_pulls = True
        self.spoil_upload = False
        self.calls = []

    def item(self, kind, login, **fields):
        self.number += 1
        kind.append({"number": self.number, "state": "open", "user": {"login": login}, "body": "", **fields})
        return kind[-1]

    def refs(self, prefix):
        lines = run("git", "ls-remote", self.origin, prefix + "*").splitlines()
        pairs = (line.split("\t") for line in lines)
        return [{"ref": ref, "object": {"sha": sha}} for sha, ref in pairs if not ref.endswith("^{}")]

    def __call__(self, path, method="GET", body=None, pages=False):
        self.calls.append((method, path))
        path, _, query = path.partition("?")
        if path == f"repos/{common.UPSTREAM}/releases":
            return self.upstream
        path = path.removeprefix(f"repos/{FORK}/")
        if (method, path) == ("GET", "issues"):
            return self.issues + [{**pull, "pull_request": {}} for pull in self.pulls]
        if (method, path) == ("GET", "pulls"):
            wanted = dict(part.split("=", 1) for part in query.split("&"))
            return [
                pull for pull in self.pulls
                if wanted["state"] in ("all", pull["state"])
                and wanted.get("head", "").partition(":")[2] in ("", pull["head"]["ref"])
            ]
        if (method, path) == ("GET", "releases"):
            return self.releases
        if path.startswith("git/matching-refs/"):
            return self.refs("refs/" + path.removeprefix("git/matching-refs/"))
        if re.fullmatch("actions/runs/[0-9]+/jobs", path):
            return {"jobs": self.jobs}
        if (method, path) == ("POST", "issues"):
            return self.item(self.issues, upstream.BOT, title=body["title"], body=body["body"])
        if (method, path) == ("POST", "pulls"):
            if not self.may_open_pulls:
                raise common.Failure("GitHub Actions is not permitted to create or approve pull requests")
            head = {"ref": body["head"], "repo": {"full_name": FORK}}
            return self.item(self.pulls, upstream.BOT, title=body["title"], body=body["body"], head=head)
        if match := re.fullmatch("issues/([0-9]+)/comments", path):
            return self.comments.append((int(match[1]), body["body"]))
        if re.fullmatch("issues/[0-9]+/assignees", path):
            return None
        if method == "PATCH" and (match := re.fullmatch("(?:issues|pulls)/([0-9]+)", path)):
            return next(i for i in self.issues + self.pulls if i["number"] == int(match[1])).update(body)
        raise AssertionError(f"Unexpected call: {method} {path}")

    def gh_release(self, command, tag, *options, check=True):
        self.calls.append(("release", command))
        if command == "create":
            assert "--draft" in options and not any(r["tag_name"] == tag for r in self.releases)
            files = [Path(o) for o in options if Path(o).is_file() and not o.endswith("notes.md")]
            assets = [
                {"name": file.name, "size": file.stat().st_size - self.spoil_upload, "state": "uploaded",
                 "digest": "sha256:" + hashlib.sha256(file.read_bytes()).hexdigest()}
                for file in files
            ]
            self.releases.append({"tag_name": tag, "draft": True, "prerelease": "--prerelease" in options,
                                  "options": options, "assets": assets})
        elif command == "edit":
            assert options == ("--draft=false",)
            next(r for r in self.releases if r["tag_name"] == tag)["draft"] = False
            run("git", "--git-dir", self.origin, "tag", tag, "main")
        elif command == "delete":
            self.releases = [r for r in self.releases if r["tag_name"] != tag]


class Case(unittest.TestCase):
    """An upstream at v0.18.0 and a fork of it at version 1.0.0, released."""

    def setUp(self):
        folder = tempfile.TemporaryDirectory(ignore_cleanup_errors=True)
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.addCleanup(os.chdir, os.getcwd())
        self.origin = str(self.root / "origin.git")
        self.up = self.root / "upstream"
        self.fork = self.root / "fork"
        (self.root / "gitconfig").write_text(
            f"[user]\nname = {upstream.BOT}\nemail = {upstream.BOT_EMAIL}\n[init]\ndefaultBranch = main\n"
            "[core]\nautocrlf = false\n"
        )
        self.start(mock.patch.dict(os.environ, {
            "GIT_CONFIG_GLOBAL": str(self.root / "gitconfig"), "GIT_CONFIG_NOSYSTEM": "1",
            "GITHUB_OUTPUT": str(self.root / "output"), "GITHUB_ACTIONS": "true",
        }))
        self.github = FakeGitHub(self.origin)
        self.start(mock.patch.object(upstream, "gh", self.github))
        self.start(mock.patch.object(release, "gh", self.github))
        self.start(mock.patch.object(release, "gh_release", self.github.gh_release))

        run("git", "init", "-q", str(self.up))
        self.upstream_release("v0.18.0", {
            "README.md": "# Spotifast\n", "src/app.rs": FILLER, "build.rs": "fn main() {}\n",
            ".github/workflows/ci.yml": "upstream\n", "renovate.json": "{}\n",
            "assets/update-public-key.hex": "ab" * 32 + "\n",
            upstream.INSTALLER: WXS.format(name="Spotifast", code="UP", maker="Carmine Paolino", rest=FILLER),
            "packaging/release-notes/v0.18.0.md": "notes\n",
        })
        run("git", "clone", "-q", "--no-tags", str(self.up), str(self.fork))
        os.chdir(self.fork)
        base = run("git", "rev-parse", "HEAD")
        run("git", "rm", "-q", ".github/workflows/ci.yml", "renovate.json")
        self.commit("The fork", {
            "Cargo.toml": manifest("1.0.0", FORK), "Cargo.lock": lock("1.0.0"),
            "README.md": "# Local Files\n\nThis version is based on 0.18.0 and adds local files.\n",
            "CHANGELOG.md": "# Changelog\n\nWhat changed.\n\n## 1.0.0\n\nBased on Spotifast 0.18.0.\n",
            "CONTRIBUTING.md": "ours\n", ".github/workflows/local-files-ci.yml": "ours\n",
            "assets/update-public-key.hex": public_key() + "\n", common.BASE: f"v0.18.0 {base}\n",
            upstream.INSTALLER: WXS.format(name="Spotifast-local-files", code="FORK", maker="perscribe", rest=FILLER),
            "packaging/release-notes/v1.0.0.md": "Our first.\n",
        })
        run("git", "init", "-q", "--bare", self.origin)
        run("git", "remote", "set-url", "origin", self.origin)
        run("git", "tag", "v1.0.0")
        run("git", "push", "-q", "origin", "main", "v1.0.0")
        self.github.releases.append({"tag_name": "v1.0.0", "draft": False, "prerelease": False, "assets": []})

    def start(self, patch):
        patch.start()
        self.addCleanup(patch.stop)

    @staticmethod
    def write(folder, files):
        for name, content in files.items():
            path = Path(folder, name)
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(content.encode())

    def commit(self, message, files):
        self.write(self.fork, files)
        run("git", "add", "-A")
        run("git", "commit", "-q", "-m", message)

    def push(self):
        run("git", "push", "-q", "origin", "HEAD:main")

    def upstream_release(self, tag, files, **flags):
        version = tag.removeprefix("v")
        if re.fullmatch(r"[0-9.]+", version):
            files = {"Cargo.toml": manifest(version, common.UPSTREAM), "Cargo.lock": lock(version), **files}
        self.write(self.up, files)
        run("git", "add", "-A", cwd=self.up)
        run("git", "commit", "-q", "-m", f"Release {tag}", cwd=self.up)
        run("git", "tag", tag, cwd=self.up)
        self.github.upstream.append({
            "tag_name": tag, "draft": False, "prerelease": False, "published_at": days_ago(30), **flags})

    def call(self, module, *arguments, fails=False):
        """Runs a command as the workflow does. Returns its outputs."""
        outputs = Path(os.environ["GITHUB_OUTPUT"])
        outputs.write_text("")
        log = io.StringIO()
        with contextlib.redirect_stdout(log), contextlib.redirect_stderr(log):
            status = module.main(list(arguments))
        self.log = log.getvalue()
        self.assertEqual(status, 1 if fails else 0, self.log)
        return dict(line.split("=", 1) for line in outputs.read_text().splitlines())

    def look(self, *options, key="yes", **how):
        return self.call(upstream, "look", "--repository", FORK, "--key", key, "--upstream-url", str(self.up),
                         *options, **how)

    def prepare(self, *options, key="yes"):
        """The prepare job. Returns every output of it."""
        found = {"key": key, **self.look(*options, key=key)}
        if found["action"] != "merge":
            return found
        branch = f"update/{found['tag']}"
        run("git", "switch", "-q", "-C", branch)
        found |= self.call(upstream, "merge", "--for-workflow", "--tag", found["tag"], "--commit", found["upstream"])
        if found["result"] == "clean":
            found |= self.call(upstream, "bump", "--for-workflow", "--held", found["held"], "--repository", FORK)
            self.bundle = str(self.root / "update.bundle")
            run("git", "bundle", "create", self.bundle, f"{found['main']}..{branch}")
        else:
            run("git", "merge", "--abort")
        run("git", "switch", "-q", "main")
        run("git", "branch", "-D", branch)
        return found

    @staticmethod
    def state(found):
        return ["--repository", FORK, "--run", "https://example.invalid/run"] + [
            f"--{name}={found[name]}" for name in ("tag", "held", "main", "upstream")]

    def propose(self, found, **how):
        return self.call(upstream, "propose", *self.state(found), "--version", found["version"],
                         "--head", found["head"], "--bundle", self.bundle, **how)

    def report(self, found, outcome="stopped"):
        return self.call(upstream, "report", *self.state(found), "--run-id", "7", "--outcome", outcome,
                         f"--key={found['key']}", f"--version={found.get('version', '')}",
                         f"--head={found.get('head', '')}", f"--merge={found.get('result', '')}",
                         f"--files={found.get('files', '')}")

    def decide(self, mode="main", commit=None, ref="main", switch="", **how):
        return self.call(release, "decide", "--repository", FORK, "--mode", mode, "--ref", ref,
                         "--commit", commit or run("git", "rev-parse", "HEAD"), f"--switch={switch}", **how)

    def files(self, version, key=KEY):
        folder = Path(tempfile.mkdtemp(dir=self.root))
        lines = ""
        for name in release.asset_names(f"v{version}"):
            (folder / name).write_bytes(name.encode())
            lines += f"{hashlib.sha256(name.encode()).hexdigest()}  {name}\n"
        (folder / "checksums.txt").write_bytes(lines.encode())
        pem = self.root / "key.pem"
        pem.write_text(key)
        run("openssl", "pkeyutl", "-sign", "-rawin", "-inkey", str(pem), "-in", str(folder / "checksums.txt"),
            "-out", str(folder / "checksums.txt.sig"))
        return folder

    def publish(self, version, mode="main", commit=None, how="publish", files=None, switch="", **more):
        return self.call(release, "publish", "--repository", FORK, "--mode", mode, "--ref", "main", "--release", how,
                         "--commit", commit or run("git", "rev-parse", "HEAD"), "--name", "Spotifast Local Files",
                         "--files", str(files or self.files(version)), f"--switch={switch}", **more)

    def main_on_github(self):
        return run("git", "--git-dir", self.origin, "rev-parse", "main")

    def published(self):
        return [r["tag_name"] for r in self.github.releases if not r["draft"]]


class Upstream(Case):
    def test_a_clean_release_goes_all_the_way(self):
        self.upstream_release("v0.18.1", {"src/app.rs": FILLER.replace("line 3\n", "line three\n")})
        self.upstream_release("v0.19.0", {
            "README.md": "# Spotifast 0.19\n", ".github/workflows/ci.yml": "changed\n",
            ".github/workflows/new.yml": "new\n", ".github/dependabot.yml": "new\n", "renovate.json": "{1}\n",
            "CONTRIBUTING.md": "theirs\n", "assets/update-public-key.hex": "cd" * 32 + "\n",
            "src/new.rs": "new\n", "packaging/release-notes/v1.0.0.md": "theirs\n",
            "packaging/release-notes/v1.0.1.md": "theirs\n",
            "Cargo.toml": manifest("0.19.0", common.UPSTREAM, 'serde = "1"\nlog = "0.4"\n'),
            "Cargo.lock": lock("0.19.0", '\n[[package]]\nname = "log"\nversion = "0.4.0"\n'),
        })
        before = self.main_on_github()
        found = self.prepare()
        self.assertEqual((found["tag"], found["held"], found["version"], found["auto"], found["result"]),
                         ("v0.19.0", "v0.18.0", "1.0.1", "true", "clean"))

        def show(path):
            return common.show(found["head"], path)

        self.assertEqual(common.package_version(found["head"]), "1.0.1")
        self.assertIn('name = "spotifast"\nversion = "1.0.1"', show("Cargo.lock"))
        self.assertIn('name = "log"', show("Cargo.lock"))
        self.assertIn('log = "0.4"', show("Cargo.toml"))
        self.assertIn(f'repository = "https://github.com/{FORK}"', show("Cargo.toml"))
        self.assertIn("based on 0.19.0", show("README.md"))
        self.assertEqual(show("CONTRIBUTING.md"), "ours\n")
        self.assertEqual(show("assets/update-public-key.hex").strip(), public_key())
        self.assertEqual(show("packaging/release-notes/v1.0.0.md"), "Our first.\n")
        self.assertEqual(show(common.BASE), f"v0.19.0 {found['upstream']}\n")
        self.assertEqual(common.names("ls-tree", "-r", "-z", "--name-only", found["head"], ".github", "renovate.json"),
                         [".github/workflows/local-files-ci.yml"])
        notes = show("packaging/release-notes/v1.0.1.md")
        for tag in ("v0.19.0", "v0.18.1"):
            self.assertIn(f"https://github.com/crmne/spotifast/releases/tag/{tag}", notes)
        self.assertNotIn("Changes to this version itself", notes)
        self.assertLess(show("CHANGELOG.md").index("## 1.0.1"), show("CHANGELOG.md").index("## 1.0.0"))
        # Upstream stays a real ancestor, so the next merge starts from it.
        self.assertTrue(common.is_ancestor(found["upstream"], found["head"]))
        self.assertIn("[skip ci]", run("git", "log", "-1", "--format=%B", found["head"]))

        decision = self.decide("update", found["head"])
        self.assertEqual(decision, {"build": "true", "release": "publish", "tag": "v1.0.1", "version": "1.0.1"})
        self.assertEqual(self.main_on_github(), before)
        self.publish("1.0.1", "update", found["head"])
        self.assertEqual(self.main_on_github(), found["head"])
        self.assertEqual(self.published(), ["v1.0.0", "v1.0.1"])
        self.report(found, "published")
        self.assertEqual(self.github.issues, [])

        # The next day: nothing. The next release merges on top.
        run("git", "pull", "-q", "--tags", "origin", "main")
        self.call(upstream, "verify")
        self.assertEqual(self.look()["action"], "none")
        self.upstream_release("v0.19.1", {"src/app.rs": FILLER})
        self.commit("Our own work", {"src/ours.rs": "ours\n"})
        again = self.prepare()
        self.assertEqual((again["version"], again["held"], again["result"]), ("1.0.2", "v0.19.0", "clean"))
        self.assertIn("Changes to this version itself",
                      common.show(again["head"], "packaging/release-notes/v1.0.2.md"))

    def test_a_conflict_opens_one_issue_and_keeps_it(self):
        self.commit("Ours", {"src/app.rs": FILLER.replace("line 3\n", "ours\n")})
        self.push()
        self.upstream_release("v0.19.0", {"src/app.rs": FILLER.replace("line 3\n", "theirs\n")})
        before = self.main_on_github()
        found = self.prepare()
        self.assertEqual((found["result"], found["files"]), ("conflict", '["src/app.rs"]'))
        self.assertNotIn("head", found)
        self.report(found)
        [issue] = self.github.issues
        self.assertIn("`src/app.rs`", issue["body"])
        self.assertIn("update-upstream.ps1", issue["body"])
        self.assertEqual(self.look()["action"], "none")
        # By hand it is tried again, and the same issue is used.
        self.report(self.prepare("--manual"))
        self.assertEqual((len(self.github.issues), self.github.comments), (1, []))
        # So is a newer release, which takes the issue over.
        self.upstream_release("v0.19.1", {"src/new.rs": "new\n"})
        newer = self.prepare()
        self.assertEqual(newer["tag"], "v0.19.1")
        self.report(newer)
        self.assertEqual((len(self.github.issues), len(self.github.comments)), (1, 1))
        self.assertIn("0.19.1", issue["title"])
        # Closed by the owner: not again for this version.
        issue["state"] = "closed"
        self.assertEqual(self.look("--manual")["action"], "none")
        self.assertEqual((self.main_on_github(), self.published()), (before, ["v1.0.0"]))

    def test_a_failed_check_publishes_nothing_and_names_the_step(self):
        self.upstream_release("v0.19.0", {"src/new.rs": "new\n"})
        found = self.prepare()
        self.github.jobs = [
            {"name": "Find and merge", "conclusion": "success", "steps": []},
            {"name": "Release / Checks / Windows checks", "conclusion": "failure",
             "steps": [{"name": "Clippy", "conclusion": "success"}, {"name": "Tests", "conclusion": "failure"}]},
        ]
        self.report(found)
        self.assertIn("`Release / Checks / Windows checks`: `Tests`", self.github.issues[0]["body"])
        self.assertEqual((self.look()["action"], self.published()), ("none", ["v1.0.0"]))
        # A change on main may have fixed it.
        self.commit("A fix", {"src/fix.rs": "fix\n"})
        self.push()
        fixed = self.prepare()
        self.publish("1.0.1", "update", fixed["head"])
        self.report(fixed, "published")
        self.assertEqual(self.github.issues[0]["state"], "closed")

    def test_installer_identity_is_kept(self):
        ours = common.show("HEAD", upstream.INSTALLER)
        self.upstream_release("v0.19.0", {upstream.INSTALLER: WXS.format(
            name="Spotifast", code="UP", maker="Carmine Paolino", rest=FILLER.replace("line 9\n", "fixed\n"))})
        found = self.prepare()
        self.assertEqual(found["result"], "clean")
        self.assertEqual(common.show(found["head"], upstream.INSTALLER).strip(),
                         ours.replace("line 9\n", "fixed\n").strip())
        # A second definition merges without a conflict, and is refused.
        self.upstream_release("v0.19.1", {upstream.INSTALLER: WXS.format(
            name="Spotifast", code="UP", maker="Carmine Paolino", rest=FILLER + '<?define UpgradeCode = "{UP}" ?>\n')})
        found = self.prepare()
        self.assertEqual((found["result"], found["files"]), ("identity", f'["{upstream.INSTALLER}"]'))
        self.report(found)
        self.assertIn("must stay this app's own", self.github.issues[0]["body"])

    def test_only_stable_newer_releases_count(self):
        self.assertEqual(self.look(), {"action": "none"})
        self.upstream_release("v0.19.0-rc1", {"a": "1"}, prerelease=True)
        self.upstream_release("v0.19.0", {"a": "2"}, draft=True)
        self.upstream_release("v0.18.9", {"a": "3"}, prerelease=True)
        self.upstream_release("nightly", {"a": "4"})
        # A tag without a release is not out yet.
        self.upstream_release("v0.20.0", {"a": "5"})
        self.github.upstream.pop()
        # A late fix to an older version, made after the one we have.
        self.upstream_release("v0.17.9", {"a": "6"})
        self.assertEqual(self.look(), {"action": "none"})

    def test_a_release_waits_before_it_is_taken(self):
        self.upstream_release("v0.19.0", {"a": "1"}, published_at=days_ago(1.9))
        self.assertEqual(self.look(), {"action": "none"})
        self.assertIn("v0.19.0 waits until it has been out for 2 days", self.log)
        # Run by hand it waits too, unless told not to.
        self.assertEqual(self.look("--manual"), {"action": "none"})
        self.assertEqual(self.look("--manual", "--now")["tag"], "v0.19.0")
        for setting, taken in (("1", True), ("0", True), (" 1 ", True), ("3", False), ("9" * 5000, False),
                               ("", False), ("-1", False), ("1.5", False), ("soon", False), ("\u0661", False)):
            self.assertEqual("tag" in self.look(f"--wait-days={setting}"), taken, setting[:9])
        self.github.upstream[-1]["published_at"] = days_ago(2.01)
        self.assertEqual(self.look()["tag"], "v0.19.0")
        self.assertEqual(self.look("--wait-days=soon")["tag"], "v0.19.0")
        # The newest that waited long enough, not the newest of all.
        self.upstream_release("v0.19.1", {"a": "2"}, published_at=days_ago(2.5))
        self.upstream_release("v0.19.2", {"a": "3"}, published_at=days_ago(0.1))
        self.assertEqual(self.look()["tag"], "v0.19.1")
        self.assertEqual(self.look("--now")["tag"], "v0.19.2")
        # Without a date nobody knows that it waited.
        for date in (None, "", "yesterday", days_ago(-5)):
            self.github.upstream[-2]["published_at"] = date
            self.assertEqual(self.look()["tag"], "v0.19.0")

    def test_a_release_taken_early_is_not_undone(self):
        self.upstream_release("v0.19.0", {"a": "1"}, published_at=days_ago(5))
        self.upstream_release("v0.19.1", {"a": "2"}, published_at=days_ago(0.1))
        found = self.prepare("--now")
        self.publish("1.0.1", "update", found["head"])
        run("git", "pull", "-q", "--tags", "origin", "main")
        self.assertEqual(self.look(), {"action": "none"})
        self.assertIn("main holds Spotifast v0.19.1", self.log)

    def test_hostile_names_go_nowhere(self):
        for tag in ("v9.9.9$(id)", "v9.9.9;id", "v9.9.9`id`", "v9.9.9\naction=merge", "v9.9.9\n", "v9.9", "v09.9.9",
                    "v٩.9.9", "v9.9.9/../x", "--upload-pack=x", "v9999999.0.0"):
            self.github.upstream.append({
                "tag_name": tag, "draft": False, "prerelease": False, "published_at": days_ago(30)})
        run("git", "tag", "v9.9.9$(id)", cwd=self.up)
        self.assertEqual(self.look(), {"action": "none"})
        self.call(upstream, "merge", "--tag", "v9.9.9$(id)", fails=True)
        self.assertEqual(upstream.code("a`@someone`\n<b>"), "`a?@someone??<b>`")
        with self.assertRaises(common.Failure):
            common.output(tag="v1\naction=merge")

    def test_a_pull_request_or_a_persons_branch_means_handled(self):
        self.upstream_release("v0.19.0", {"a": "1"})
        head = {"ref": "update/v0.19.0", "repo": {"full_name": "stranger/fork"}}
        pull = self.github.item(self.github.pulls, "stranger", head=head)
        marker = upstream.marker("v0.19.0", "conflict", "a" * 40, "b" * 40, "yes")
        issue = self.github.item(self.github.issues, "stranger", body=marker, state="closed")
        # Strangers cannot hold an update up.
        self.assertEqual(self.look()["action"], "merge")
        for state in ("open", "closed"):
            pull.update(head={"ref": "update/v0.19.0", "repo": {"full_name": FORK}}, state=state)
            self.assertEqual(self.look()["action"], "none")
        self.github.pulls.clear()
        issue["user"]["login"] = upstream.BOT
        self.assertEqual(self.look()["action"], "none")
        self.github.issues.clear()
        with mock.patch.dict(os.environ, {"GIT_COMMITTER_EMAIL": "person@example.invalid"}):
            mine = run("git", "commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "by hand")
        run("git", "push", "-q", "origin", f"{mine}:refs/heads/update/v0.19.0")
        self.assertEqual(self.look()["action"], "none")
        self.assertIn("Someone is working", self.log)

    def test_it_waits_for_a_version_that_is_not_out(self):
        self.upstream_release("v0.19.0", {"a": "1"})
        self.commit("Version 1.1.0", {"Cargo.toml": manifest("1.1.0", FORK), "Cargo.lock": lock("1.1.0")})
        self.assertEqual(self.look()["action"], "none")
        self.assertIn("1.1.0 on main is not published yet", self.log)

    def test_without_the_key_the_issue_says_so(self):
        self.upstream_release("v0.19.0", {"a": "1"})
        self.report(self.prepare(key="no"))
        self.assertIn("UPSTREAM_PUSH_KEY", self.github.issues[0]["body"])
        self.assertEqual(self.look(key="no")["action"], "none")
        self.assertEqual(self.look(key="yes")["action"], "merge")

    def test_the_off_switch_opens_a_pull_request(self):
        for switch in ("false", "False", "off", "no", "0", "treu"):
            self.assertFalse(common.automatic(switch), switch)
        for switch in ("", "true", " TRUE "):
            self.assertTrue(common.automatic(switch), switch)
        self.upstream_release("v0.19.0", {"build.rs": "fn main() { }\n"})
        found = self.prepare("--switch=false")
        self.assertEqual(found["auto"], "false")
        before = self.main_on_github()
        old = self.github.item(self.github.pulls, upstream.BOT,
                               head={"ref": "update/v0.18.5", "repo": {"full_name": FORK}})
        self.propose(found)
        pull = self.github.pulls[-1]
        self.assertIn("Create a merge commit", pull["body"])
        self.assertIn("`build.rs`", pull["body"])
        self.assertEqual((old["state"], pull["state"]), ("closed", "open"))
        self.assertEqual(self.main_on_github(), before)
        self.assertEqual(self.look()["action"], "none")
        # Merged as a merge commit, a draft follows and the next look is quiet.
        run("git", "fetch", "-q", "origin")
        run("git", "merge", "-q", "--no-ff", "-m", "Merge pull request", "origin/update/v0.19.0")
        self.push()
        self.assertNotIn("skip ci", run("git", "log", "-1", "--format=%B"))
        self.assertEqual(self.decide(switch="false")["release"], "draft")
        self.publish("1.0.1", how="draft")
        self.assertEqual(self.published(), ["v1.0.0"])
        self.assertEqual(self.look()["action"], "none")

    def test_a_refused_pull_request_becomes_an_issue_with_a_link(self):
        self.upstream_release("v0.19.0", {"a": "1"})
        found = self.prepare("--switch=false")
        self.github.may_open_pulls = False
        self.propose(found, fails=True)
        self.report(found)
        self.assertIn("compare/main...update/v0.19.0?expand=1", self.github.issues[0]["body"])
        self.commit("Other work", {"b": "1"})
        self.push()
        run("git", "fetch", "-q", "origin")
        self.assertEqual(self.look()["action"], "none")

    def test_a_squashed_update_is_noticed(self):
        self.upstream_release("v0.19.0", {"a": "1"})
        found = self.prepare()
        run("git", "merge", "-q", "--squash", found["head"])
        run("git", "commit", "-q", "-m", "Squashed")
        self.push()
        self.call(upstream, "verify", fails=True)
        self.decide(fails=True)
        self.assertIn("squashed", self.log)
        run("git", "merge", "-q", "-s", "ours", "--no-edit", found["upstream"])
        self.call(upstream, "verify")

    def test_a_dry_run_changes_nothing(self):
        self.upstream_release("v0.19.0", {"src/app.rs": "x\n"})
        self.look()
        before = run("git", "rev-parse", "HEAD")
        self.call(upstream, "merge", "--dry-run", "--tag", "v0.19.0")
        self.assertEqual((run("git", "rev-parse", "HEAD"), run("git", "status", "--porcelain")), (before, ""))
        self.assertEqual(len(run("git", "worktree", "list").splitlines()), 1)


class Release(Case):
    def version(self, version, notes="Notes.\n"):
        files = {"Cargo.toml": manifest(version, FORK), "Cargo.lock": lock(version)}
        if notes:
            files[f"packaging/release-notes/v{version}.md"] = notes
        self.commit(f"Version {version}", files)
        self.push()

    def test_an_ordinary_push_releases_nothing(self):
        self.commit("Work", {"a": "1"})
        self.push()
        self.assertEqual(self.decide()["build"], "false")

    def test_a_new_version_on_main_is_published_once(self):
        self.version("1.1.0")
        self.assertEqual(self.decide()["release"], "publish")
        self.publish("1.1.0")
        self.assertEqual(self.published(), ["v1.0.0", "v1.1.0"])
        self.assertIn(run("git", "rev-parse", "HEAD"), self.github.releases[-1]["options"])
        self.assertEqual(self.decide()["build"], "false")
        self.publish("1.1.0", fails=True)
        self.assertEqual(len(self.github.releases), 2)

    def test_an_older_version_is_refused(self):
        self.version("1.1.0")
        self.publish("1.1.0")
        for version in ("1.0.9", "0.19.0", "1.1.0-rc1"):
            self.version(version)
            self.decide(fails=True)
            self.assertIn("not newer", self.log)
            self.publish(version, fails=True)
        # A pre-release does not block a stable version below it.
        self.version("2.0.0-rc1")
        self.publish("2.0.0-rc1")
        self.assertTrue(self.github.releases[-1]["prerelease"])
        self.version("1.1.1")
        self.assertEqual(self.decide()["build"], "true")

    def test_versions_sort(self):
        rising = ["1.0.0-alpha", "1.0.0-alpha.1", "1.0.0-alpha.beta", "1.0.0-rc2", "1.0.0", "1.0.2", "1.0.10", "1.10.0"]
        self.assertEqual(sorted(reversed(rising), key=release.order), rising)
        for bad in ("1.0", "01.0.0", "1.0.0\n", "1.0.0-", "v1.0.0", "1.0.0+x"):
            self.assertIsNone(release.order(bad), bad)

    def test_a_tag_by_hand(self):
        self.version("1.1.0")
        run("git", "push", "-q", "origin", "HEAD:refs/tags/v1.1.0")
        self.assertEqual(self.decide("tag", ref="v1.1.0")["release"], "publish")
        self.decide("tag", ref="v1.2.0", fails=True)
        # The run for main leaves it to the tag's.
        self.assertEqual(self.decide()["build"], "false")
        # Publishing a draft makes its tag, whose run has nothing to do.
        self.github.releases.append({"tag_name": "v1.1.0", "draft": False, "prerelease": False, "assets": []})
        self.assertEqual(self.decide("tag", ref="v1.1.0")["build"], "false")

    def test_a_tag_away_from_main_is_refused(self):
        self.commit("Elsewhere", {"Cargo.toml": manifest("1.1.0", FORK), "Cargo.lock": lock("1.1.0"),
                                  "packaging/release-notes/v1.1.0.md": "x\n"})
        self.decide("tag", ref="v1.1.0", fails=True)
        self.assertIn("not on main", self.log)

    def test_a_dry_run_releases_nothing(self):
        self.assertEqual(self.decide("dry-run"), {
            "build": "true", "release": "none", "tag": "v1.0.0", "version": "1.0.0"})

    def test_missing_pieces_stop_it(self):
        self.version("1.1.0", notes=None)
        self.decide(fails=True)
        self.assertIn("Write packaging/release-notes/v1.1.0.md", self.log)
        self.version("1.1.1")
        self.commit("Lock", {"Cargo.lock": lock("1.1.0")})
        self.push()
        self.decide(fails=True)
        self.assertIn("Cargo.lock", self.log)
        self.version("1.1.2")
        self.commit("Key", {"assets/update-public-key.hex": "\n"})
        self.push()
        self.decide(fails=True)
        self.assertIn("holds no key", self.log)

    def test_bad_files_are_never_published(self):
        self.version("1.1.0")

        def spoil(change):
            folder = self.files("1.1.0")
            change(folder)
            return folder

        msi = release.asset_names("v1.1.0")[0]
        for name, files in {
            "another key": self.files("1.1.0", OTHER_KEY),
            "changed file": spoil(lambda f: (f / msi).write_bytes(b"x")),
            "changed list": spoil(lambda f: (f / "checksums.txt").write_bytes(
                b"\n".join(reversed((f / "checksums.txt").read_bytes().splitlines())) + b"\n")),
            "missing file": spoil(lambda f: (f / msi).unlink()),
            "extra file": spoil(lambda f: (f / "extra.exe").write_bytes(b"x")),
            "no signature": spoil(lambda f: (f / "checksums.txt.sig").unlink()),
            "other version": self.files("1.0.9"),
        }.items():
            with self.subTest(name):
                self.publish("1.1.0", files=files, fails=True)
        self.assertNotIn(("release", "create"), self.github.calls)

    def test_a_broken_upload_leaves_no_draft(self):
        self.version("1.1.0")
        self.github.spoil_upload = True
        self.publish("1.1.0", fails=True)
        self.assertEqual([r["tag_name"] for r in self.github.releases], ["v1.0.0"])
        self.github.spoil_upload = False
        self.publish("1.1.0")

    def test_a_waiting_draft_is_left_alone(self):
        self.version("1.1.0")
        self.publish("1.1.0", how="draft")
        self.publish("1.1.0", how="draft")
        self.publish("1.1.0", how="publish", fails=True)
        self.assertEqual([r["draft"] for r in self.github.releases], [False, True])

    def test_an_update_never_overwrites_a_main_that_moved(self):
        self.upstream_release("v0.19.0", {"a": "1"})
        found = self.prepare()
        self.commit("Meanwhile", {"b": "1"})
        self.push()
        now = self.main_on_github()
        self.publish("1.0.1", "update", found["head"], fails=True)
        self.assertIn("main changed", self.log)
        self.assertEqual((self.main_on_github(), self.published()), (now, ["v1.0.0"]))

    def test_switching_off_during_the_builds(self):
        self.upstream_release("v0.19.0", {"a": "1"})
        found = self.prepare()
        before = self.main_on_github()
        self.publish("1.0.1", "update", found["head"], switch="false", fails=True)
        self.assertEqual((self.main_on_github(), self.published()), (before, ["v1.0.0"]))
        self.version("1.1.0")
        self.publish("1.1.0", switch="false")
        self.assertEqual([r["draft"] for r in self.github.releases], [False, True])

    def test_publishing_can_be_repeated_after_the_push(self):
        self.upstream_release("v0.19.0", {"a": "1"})
        found = self.prepare()
        self.github.spoil_upload = True
        self.publish("1.0.1", "update", found["head"], fails=True)
        self.assertEqual(self.main_on_github(), found["head"])
        self.report(found)
        self.assertIn("Re-run failed jobs", self.github.issues[0]["body"])
        self.github.spoil_upload = False
        self.publish("1.0.1", "update", found["head"])
        self.report(found, "published")
        self.assertEqual((self.github.issues[0]["state"], self.published()), ("closed", ["v1.0.0", "v1.0.1"]))


class RepoPage(unittest.TestCase):
    """sync-repo-page.py: the file in the repository and what it would change."""

    def write(self, page):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        path = Path(folder.name, "repo-page.json")
        path.write_text(json.dumps(page), encoding="utf-8")
        return path

    def test_the_real_file_is_valid(self):
        page = sync_repo_page.load(sync_repo_page.CONFIG)
        self.assertNotRegex(page["description"], r"\d+\.\d+", "a version in the description goes stale")

    def test_bad_files_are_refused(self):
        for page, reason in [
            ({"topics": ["Rust"]}, "Rust"),
            ({"topics": [f"t{n}" for n in range(21)]}, "21 topics"),
            ({"topics": ["rust", "rust"]}, "twice"),
            ({"settings": {"private": False}}, "'private'"),
            ({"settings": {"has_wiki": "no"}}, "true or false"),
            ({"homepage": "http://example.com"}, "https://"),
            ({"description": "x" * 351}, "350"),
            ({"funding": "x"}, "unknown key"),
        ]:
            with self.subTest(reason), self.assertRaisesRegex(sync_repo_page.Failure, re.escape(reason)):
                sync_repo_page.load(self.write(page))

    def test_only_differences_are_planned(self):
        wanted = {
            "description": "New",
            "homepage": "",
            "topics": ["rust", "egui"],
            "settings": {"has_wiki": False, "allow_squash_merge": False},
            "private_vulnerability_reporting": True,
        }
        live = {"description": "Old", "homepage": None, "topics": ["egui", "rust"], "has_wiki": True,
                "allow_squash_merge": False, "private": False}
        patch, topics, switch, lines = sync_repo_page.plan(wanted, live, False)
        self.assertEqual((patch, topics, switch), ({"description": "New", "has_wiki": False}, None, True))
        self.assertEqual(len(lines), 3)
        self.assertEqual(sync_repo_page.plan(wanted, {**live, **patch}, True)[:3], ({}, None, None))

    def test_topics_and_a_private_repository(self):
        wanted = {"topics": ["rust"], "private_vulnerability_reporting": True}
        _, topics, switch, lines = sync_repo_page.plan(wanted, {"topics": ["old"], "private": True}, None)
        self.assertEqual((topics, switch), (["rust"], None))
        self.assertEqual(lines[0], "topics: +rust, -old")
        self.assertIn("only for public", lines[1])


class WorkflowCalls(unittest.TestCase):
    """check-workflow-calls.py: a reusable call GitHub would refuse to start."""

    CALLED = (
        "on:\n  workflow_call:\n    inputs:\n      tag: {type: string, required: true}\n"
        "    secrets:\n      KEY: {required: true}\n"
        "permissions: {}\n"
        "jobs:\n  wait:\n    runs-on: ubuntu-latest\n    permissions:\n      actions: read\n    steps: []\n"
        "  publish:\n    runs-on: ubuntu-latest\n    permissions:\n      contents: write\n    steps: []\n"
    )

    def problems(self, job):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        flows = Path(folder.name, ".github", "workflows")
        flows.mkdir(parents=True)
        (flows / "called.yml").write_text(self.CALLED, encoding="utf-8")
        (flows / "caller.yml").write_text(
            "on: workflow_dispatch\npermissions: {}\njobs:\n  go:\n" + job, encoding="utf-8"
        )
        return check_workflow_calls.check(Path(folder.name))

    def test_the_real_workflows_can_start(self):
        self.assertEqual(check_workflow_calls.check(), [])

    def test_a_call_granting_less_than_a_called_job_asks_fails(self):
        found = self.problems(
            "    permissions:\n      contents: write\n    uses: ./.github/workflows/called.yml\n"
            "    with: {tag: v1}\n    secrets: {KEY: x}\n"
        )
        self.assertEqual(len(found), 1)
        self.assertIn("actions: read", found[0])

    def test_missing_and_unknown_inputs_and_secrets_fail(self):
        found = self.problems(
            "    permissions:\n      actions: read\n      contents: write\n"
            "    uses: ./.github/workflows/called.yml\n    with: {head: x}\n    secrets: {OTHER: x}\n"
        )
        self.assertEqual(len(found), 4, found)

    def test_a_complete_call_passes(self):
        found = self.problems(
            "    permissions:\n      actions: read\n      contents: write\n"
            "    uses: ./.github/workflows/called.yml\n    with: {tag: v1}\n    secrets: inherit\n"
        )
        self.assertEqual(found, [])


if __name__ == "__main__":
    unittest.main()
