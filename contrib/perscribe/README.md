# Carrying the local-files mod forward

New stable releases of upstream Spotifast (crmne/spotifast) come in by
themselves: the **Upstream** workflow merges, tests and publishes them.
[RELEASING.md](../../RELEASING.md) describes that, its off switch and its
settings. When a release does not merge by itself, the workflow opens an issue,
and the rest of this page is how to merge it by hand.

| File | What it does |
| --- | --- |
| `upstream.py` | finds, merges, versions and reports an upstream release |
| `release.py` | decides whether a commit may be released, and publishes it |
| `common.py` | what both share |
| `test_automation.py` | tests for them, without network or GitHub |
| `upstream-version` | the upstream release this tree is built on |
| `update-upstream.ps1` | the merge by hand, with the same rules |

## Merging by hand

`update-upstream.ps1` runs in Windows PowerShell 5.1 or later, with Python 3.11
or later on PATH.

```powershell
# What is new upstream, and would it merge cleanly? Changes nothing.
powershell -ExecutionPolicy Bypass -File contrib\perscribe\update-upstream.ps1 -DryRun

# Merge it on a new branch and run the checks.
powershell -ExecutionPolicy Bypass -File contrib\perscribe\update-upstream.ps1
```

The script:

1. fetches the tags of the `upstream` remote (`-Remote` picks another) into
   `refs/upstream-tags/`, because this fork numbers its own releases `vX.Y.Z`
   too;
2. finds the newest `vX.Y.Z` tag the current branch does not contain yet
   (`git merge-base --is-ancestor`), or says the branch is up to date;
3. refuses to run with uncommitted changes or a detached HEAD;
4. creates `update/<tag>` from the current branch and merges the tag with a
   real merge commit, so the mod's own history stays intact;
5. settles what is always ours: the version, the README, the workflows, the
   signing key and the rest of `OURS` in `upstream.py`, and records the release
   in `upstream-version`;
6. on other conflicts, stops with exit code 2, lists the conflicted files and
   leaves `update/<tag>` checked out with the merge in progress;
7. on a clean merge, runs `cargo fmt --all --check`,
   `cargo clippy --locked --all-targets -- -D warnings` and
   `cargo test --locked --all-targets`, and reports each as PASS or FAIL
   (exit code 3 when one fails).

It never pushes, and the branch it started from is never moved: `git switch`
back to it at any time. With `-DryRun` it only reports the newest tag and
whether merging it conflicts, with a trial merge in a temporary worktree.

When cargo is not on PATH, pass `-ToolchainRoot <folder>` (or set
`SPOTIFAST_TOOLCHAIN`) to a folder holding `cargo\`, `rustup\` and optionally
`w64devkit\bin`. On the GNU Windows toolchain, which lacks the native
prerequisites of MilkDrop and native Soloist audio capture, add
`-SkipMilkDrop` to run clippy and the tests with `--no-default-features`.

## Resolving conflicts

Keep both sides: upstream's change and the mod's behaviour. Read each
upstream commit that touches the same code as the mod (`git log
upstream-tags/<old-tag>..upstream-tags/<new-tag> -- <file>`) before choosing. The mod's code lives mostly
in `src/mixed_playback.rs`, `src/mixed_queue.rs`, `src/local_library.rs`,
`src/session_reads.rs` and marked parts of `src/app.rs` and `src/backend.rs`.
Then commit the merge, rerun the three checks above, and write the next version,
its notes and its changelog entry:

```powershell
python contrib\perscribe\upstream.py bump --held v0.18.0 --repository perscribe/spotifast-local-files
```

`--held` is the upstream release `main` was on before. Put the result on `main`
as a fast-forward or a merge commit, never squashed: upstream's commits must stay
in the history, or the next merge has no common ground. This is the one exception
to the linear history that `AGENTS.md` asks for, and CI checks it. Once it
is on `main` and CI passes, it is released like any new version.

### Workflows

Upstream's workflows sign with upstream's accounts and publish to upstream's
website, package repositories and issue tracker, so none of them is kept here.
This fork has its own four, under names upstream does not use:
`local-files-ci.yml`, `local-files-release.yml`, `local-files-upstream.yml` and
`local-files-repo-page.yml`.
`renovate.json` is gone too. A merge never takes anything in `.github` from
upstream.

Now and then, read upstream's changes to `ci.yml` and `release.yml`
(`git diff upstream-tags/<old-tag> upstream-tags/<new-tag> -- .github/workflows`)
and carry over what applies to Windows x64.

### After merging

- check that upstream has not added another way to install a release by itself:
  updates must come only from the repository in `Cargo.toml`, signed with the key
  in `assets/update-public-key.hex`. Anything else would replace the mod with the
  plain upstream build;
- update the pinned version in `docs/_reference/soloist-local-files-mod.md`.
