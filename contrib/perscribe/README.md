# Carrying the local-files mod forward

`update-upstream.ps1` brings a newer upstream Spotifast release
(crmne/spotifast) into this mod. It runs in Windows PowerShell 5.1 or later.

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
5. on conflicts, stops with exit code 2, lists the conflicted files and
   leaves `update/<tag>` checked out with the merge in progress;
6. on a clean merge, runs `cargo fmt --all --check`,
   `cargo clippy --locked --all-targets -- -D warnings` and
   `cargo test --locked --all-targets`, and reports each as PASS or FAIL
   (exit code 3 when one fails).

It never pushes, and the branch it started from is never moved: `git switch`
back to it at any time. With `-DryRun` it only reports the newest tag and
whether merging it conflicts, using `git merge-tree --write-tree`, which
touches neither the index nor the working tree.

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
Then commit the merge and rerun the three checks above.

### Workflows

Upstream's workflows sign with upstream's accounts and publish to upstream's
website, package repositories and issue tracker, so none of them is kept here.
This fork has its own two, under names upstream does not use:
`local-files-ci.yml` and `local-files-release.yml`. `renovate.json` is gone too.

When upstream changes one of its workflows, the merge reports it as changed
there and deleted here. Delete it again, along with any workflow that is new
upstream (a new one merges without a conflict):

```sh
git rm $(git ls-files -- .github/workflows | grep -v local-files- | sort -u)
git rm --ignore-unmatch renovate.json
```

Read upstream's changes to `ci.yml` and `release.yml` first
(`git diff upstream-tags/<old-tag> upstream-tags/<new-tag> -- .github/workflows`)
and carry over what applies to Windows x64.

### After merging

- check that `.github/workflows` holds only the two `local-files-` files;
- check that `INSTALLS_ON_ITS_OWN` in `src/updates.rs` is still `false`, and
  that upstream has not added another path that installs a release by
  itself, which would replace the mod with the plain upstream build;
- update the pinned version in `docs/_reference/soloist-local-files-mod.md`.
