#!/usr/bin/env python3
"""Decides whether a commit may become a release, and publishes it.

Used by .github/workflows/local-files-release.yml. Installed copies take a
published release by themselves, so every doubt stops here.

  release.py decide    may this commit be released? Read-only
  release.py publish   put an update on main, then make and publish the release

Modes: "main" is a commit on main whose CI passed, "update" an upstream update
that is not on main yet, "tag" a vX.Y.Z tag pushed by hand, "dry-run" a trial.
"""

import argparse
import hashlib
import re
import subprocess
import sys
import tempfile
from pathlib import Path

sys.dont_write_bytecode = True
from common import (  # noqa: E402
    PACKAGE, TARGET, Failure, automatic, exists, gh, git, is_ancestor, output, package_version, run, show, text,
    verify_base,
)

VERSION = re.compile(r"(0|[1-9][0-9]{0,5})\.(0|[1-9][0-9]{0,5})\.(0|[1-9][0-9]{0,5})(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?")
MODES = ("main", "update", "tag", "dry-run")


def order(version):
    """A sort key by semantic versioning, None for anything else."""
    match = VERSION.fullmatch(version)
    if not match:
        return None
    core = tuple(int(part) for part in match.groups()[:3])
    if match[4] is None:
        return core, 1, ()
    return core, 0, tuple((0, int(p), "") if p.isdigit() else (1, 0, p) for p in match[4].split("."))


def is_stable(version):
    return "-" not in version


def asset_names(tag):
    """Every file of a release. The two without a version keep the README's
    links to releases/latest/download working for good."""
    files = [f"{PACKAGE}-{tag}-{TARGET}", f"{PACKAGE}-windows-x64"]
    return [f"{name}.{kind}" for name in files for kind in ("msi", "zip")]


def releases(repository):
    """Every release the token can see. Drafts need a token that may write."""
    return gh(f"repos/{repository}/releases?per_page=100", pages=True)


def check_order(repository, version, published, mode):
    """Strictly newer than everything that is out, by release and by tag."""
    out = {release["tag_name"] for release in published}
    tags = {ref["ref"].removeprefix("refs/tags/") for ref in gh(f"repos/{repository}/git/matching-refs/tags/v")}
    if mode == "tag":
        tags.discard(f"v{version}")
    if f"v{version}" in out | tags:
        raise Failure(f"v{version} exists already. A version is released once; raise it in Cargo.toml.")
    for tag in out | tags:
        other = tag.removeprefix("v")
        if order(other) is None:
            continue
        # An rc of 1.1.0 does not block 1.0.2, but an rc must be the newest.
        if is_stable(version) and not is_stable(other):
            continue
        if order(other) >= order(version):
            raise Failure(f"{version} is not newer than {tag}, which is already there.")


def check_commit(commit, mode, ref):
    """What the commit itself must hold. Returns its version."""
    version = package_version(commit)
    if order(version) is None:
        raise Failure(f"Cargo.toml has no release version: {version!r}")
    if mode == "tag" and ref != f"v{version}":
        raise Failure(f"The tag is {ref!r}, but Cargo.toml says {version}.")
    if f'\nname = "spotifast"\nversion = "{version}"\n' not in show(commit, "Cargo.lock"):
        raise Failure(f"Cargo.lock does not say {version}. Run cargo check and commit it.")
    notes = f"packaging/release-notes/v{version}.md"
    if not exists(f"{commit}:{notes}") or not show(commit, notes).strip():
        raise Failure(f"Write {notes} first.")
    if not re.fullmatch("[0-9A-Fa-f]{64}", show(commit, "assets/update-public-key.hex").strip()):
        raise Failure("assets/update-public-key.hex holds no key, so no release could be verified.")
    if mode != "dry-run":
        verify_base(commit)
        if mode != "update" and not is_ancestor(commit, "refs/remotes/origin/main"):
            raise Failure("This commit is not on main. Releases come only from main.")
    return version


def decide(args):
    version = package_version(args.commit)
    published = [release for release in releases(args.repository) if not release["draft"]]
    # Every other push to main, and the tag GitHub makes when a person
    # publishes a draft, end here.
    if args.mode in ("main", "tag") and any(release["tag_name"] == f"v{version}" for release in published):
        print(f"v{version} is already released.")
        return output(build="false", release="none", tag=f"v{version}", version=version)
    if args.mode == "main" and any(
        ref["ref"] == f"refs/tags/v{version}"
        for ref in gh(f"repos/{args.repository}/git/matching-refs/tags/v{version}")
    ):
        print(f"::notice::The tag v{version} was pushed by hand, and its own run makes the release.")
        return output(build="false", release="none", tag=f"v{version}", version=version)
    check_commit(args.commit, args.mode, args.ref)
    if args.mode == "dry-run":
        release = "none"
    else:
        check_order(args.repository, version, published, args.mode)
        release = "publish" if automatic(args.switch) else "draft"
    output(build="true", release=release, tag=f"v{version}", version=version)


# --- publishing --------------------------------------------------------------


def check_files(folder, tag, public_key):
    """The files are complete, match checksums.txt, and its signature matches
    the public key that the app carries."""
    folder = Path(folder)
    expected = set(asset_names(tag))
    found = {path.name for path in folder.iterdir()}
    if found != expected | {"checksums.txt", "checksums.txt.sig"}:
        raise Failure(f"The release files are not the expected ones: {sorted(found)}")
    manifest = (folder / "checksums.txt").read_bytes()
    lines = [re.fullmatch(r"([0-9a-f]{64})  (\S+)", line) for line in manifest.decode("ascii").splitlines()]
    if None in lines or len(lines) != len(expected) or {line[2] for line in lines} != expected:
        raise Failure("checksums.txt does not list exactly the release files")
    for line in lines:
        if hashlib.sha256((folder / line[2]).read_bytes()).hexdigest() != line[1]:
            raise Failure(f"{line[2]} does not match checksums.txt")
    if (folder / "checksums.txt.sig").stat().st_size != 64:
        raise Failure("checksums.txt.sig is not an Ed25519 signature")
    with tempfile.TemporaryDirectory() as work:
        # A public key in DER is this fixed prefix and the 32 bytes.
        key = Path(work, "public.der")
        key.write_bytes(bytes.fromhex("302a300506032b6570032100" + public_key.strip()))
        answer = subprocess.run(
            ["openssl", "pkeyutl", "-verify", "-rawin", "-pubin", "-keyform", "DER", "-inkey", str(key),
             "-in", str(folder / "checksums.txt"), "-sigfile", str(folder / "checksums.txt.sig")],
            capture_output=True,
        )
    if answer.returncode:
        raise Failure("The signature of checksums.txt does not match assets/update-public-key.hex")


def land(commit):
    """Fast-forwards main to an update. Never forces: if main moved since the
    checks, what would be released is not what was checked."""
    git("fetch", "--no-tags", "--quiet", "origin", "+refs/heads/main:refs/remotes/origin/main")
    if is_ancestor(commit, "refs/remotes/origin/main"):
        return print("main already holds this update.")
    if not is_ancestor("refs/remotes/origin/main", commit):
        raise Failure("main changed while the update was checked. The next run starts again from there.")
    if git("diff", "--quiet", "refs/remotes/origin/main", commit, "--", ".github", check=False).returncode:
        raise Failure("The update changes .github, which it never may")
    git("push", "origin", f"{commit}:refs/heads/main")


def gh_release(*arguments, check=True):
    result = subprocess.run(["gh", "release", *arguments], capture_output=True)
    if check and result.returncode:
        raise Failure(f"gh release {arguments[0]}: {result.stderr.decode(errors='replace').strip()[:500]}")
    return result


def find_release(repository, tag):
    return next((release for release in releases(repository) if release["tag_name"] == tag), None)


def check_uploads(release, folder):
    """GitHub holds every byte before anybody is offered it."""
    local = {path.name: path for path in Path(folder).iterdir()}
    assets = {asset["name"]: asset for asset in release["assets"]}
    if set(assets) != set(local):
        raise Failure("The draft does not hold exactly the release files")
    for name, path in local.items():
        asset = assets[name]
        digest = "sha256:" + hashlib.sha256(path.read_bytes()).hexdigest()
        if asset["state"] != "uploaded" or asset["size"] != path.stat().st_size:
            raise Failure(f"{name} did not upload completely")
        if asset.get("digest") not in (None, digest):
            raise Failure(f"{name} changed on its way to GitHub")


def publish(args):
    version = check_commit(args.commit, args.mode, args.ref)
    tag = f"v{version}"
    # Switched off while the builds ran.
    if args.release == "publish" and not automatic(args.switch):
        if args.mode == "update":
            raise Failure("AUTO_PUBLISH was switched off. Run the Upstream workflow again for a pull request.")
        args.release = "draft"
    check_files(args.files, tag, show(args.commit, "assets/update-public-key.hex"))
    # Again, now that the builds took an hour: another run may have been faster.
    found = releases(args.repository)
    if any(release["draft"] and release["tag_name"] == tag for release in found):
        message = f"A draft of {tag} waits under Releases. Publish it, or delete it and run this job again."
        if args.mode == "main" and args.release == "draft":
            return print(f"::notice::{message}")
        raise Failure(message)
    check_order(args.repository, version, [release for release in found if not release["draft"]], args.mode)
    if args.mode == "update":
        land(args.commit)

    with tempfile.TemporaryDirectory() as folder:
        notes = Path(folder, "notes.md")
        notes.write_text(show(args.commit, f"packaging/release-notes/{tag}.md"), encoding="utf-8")
        options = ["--verify-tag"] if args.mode == "tag" else ["--target", args.commit]
        if not is_stable(version):
            options.append("--prerelease")
        files = sorted(str(path) for path in Path(args.files).iterdir())
        try:
            gh_release("create", tag, "--draft", "--title", f"{args.name} {version}", "--notes-file", str(notes),
                       *options, *files)
            draft = find_release(args.repository, tag)
            if draft is None or not draft["draft"]:
                raise Failure("GitHub did not make the draft")
            check_uploads(draft, args.files)
        except Failure:
            # Not here before this job, so it is ours to remove. A half-filled
            # draft must not be left for someone to publish.
            left = find_release(args.repository, tag)
            if left is not None and left["draft"]:
                gh_release("delete", tag, "--yes", check=False)
            raise
    if args.release != "publish":
        return print(f"::notice::The draft of {tag} is ready under Releases.")
    gh_release("edit", tag, "--draft=false")
    print(f"Published {tag}.")


def main(arguments=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    commands = parser.add_subparsers(dest="command", required=True)
    for function in (decide, publish):
        sub = commands.add_parser(function.__name__)
        sub.set_defaults(function=function)
        sub.add_argument("--repository", required=True)
        sub.add_argument("--mode", required=True, choices=MODES)
        sub.add_argument("--commit", required=True)
        sub.add_argument("--ref", default="", help="the tag's name, in tag mode")
        sub.add_argument("--switch", default="", help="the AUTO_PUBLISH variable")
        if function is publish:
            sub.add_argument("--release", required=True, choices=("draft", "publish"))
            sub.add_argument("--files", required=True)
            sub.add_argument("--name", required=True, help="the display name")
    return run(parser, arguments)


if __name__ == "__main__":
    sys.exit(main())
