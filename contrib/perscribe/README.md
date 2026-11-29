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

1. fetches the tags of the `upstream` remote (`-Remote` picks another);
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
<old-tag>..<new-tag> -- <file>`) before choosing. The mod's code lives mostly
in `src/mixed_playback.rs`, `src/mixed_queue.rs`, `src/local_library.rs`,
`src/session_reads.rs` and marked parts of `src/app.rs` and `src/backend.rs`.
Then commit the merge and rerun the three checks above.

After merging, also:

- check that `INSTALLS_ON_ITS_OWN` in `src/updates.rs` is still `false`, and
  that upstream has not added another path that installs a release by
  itself, which would replace the mod with the plain upstream build;
- update the pinned version in `docs/_reference/soloist-local-files-mod.md`.
