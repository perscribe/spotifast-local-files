# Releasing this fork

These steps are for `perscribe/spotifast-local-files`. The release sections in
`AGENTS.md` and `PACKAGING.md` describe upstream Spotifast and do not apply.

Releases are Windows x64 only. The version is this fork's own; the release notes
say which Spotifast it is based on. A suffix (`1.1.0-rc1`) makes a pre-release,
which neither `install.ps1` nor the README's links pick.

**A published release reaches everyone**: installed copies update themselves
from it. Every workflow below stops and publishes nothing when a check fails.

## What happens by itself

**A new upstream release.** Every day the **Upstream** workflow looks for a newer
stable release of Spotifast that has been out for at least 2 days, so that a bad
one can be withdrawn first. If several have, it takes the newest. If it merges without conflicts, the workflow raises
our patch version, writes the notes and changelog, and then, in this order:

1. runs all checks of **CI** on the merged code, on Windows;
2. at the same time, builds the program, the MSI and the ZIP, and tests the
   package;
3. once both passed, signs `checksums.txt` and verifies the signature against
   `assets/update-public-key.hex`;
4. checks that the version is newer than every release and tag;
5. puts the merge on `main` and publishes the release.

If anything fails, people keep the last release, and one issue says what failed
and what to do. The issue closes by itself once a version is out. To skip an
upstream version, close its issue. To try again, run **Upstream** by hand
(Actions, Upstream, Run workflow). Reopen a closed issue first.

To wait longer or shorter, set the repository variable `UPSTREAM_WAIT_DAYS` to a
whole number of days; `0` does not wait, and anything else counts as 2. To take
one release at once, run **Upstream** by hand and tick **Take the newest release
without waiting**.

**A new version of our own.** Push a commit to `main` with a new version.
**Release** starts step 2 at once, while **CI** checks the same commit. Once that
**CI** run passes, **Release** does steps 3 and 4 and publishes it; if it fails
or is cancelled, nothing is signed or published. Pushes that do not change the
version release nothing.

## The off switch

Set the repository variable `AUTO_PUBLISH` to `false` (Settings, Secrets and
variables, Actions, Variables). Then nothing is published without you:

- an upstream release that passes the checks becomes a pull request. Press
  **Merge pull request** with **Create a merge commit**, never squash or rebase:
  those lose upstream's history, and the next update would fail;
- a new version on `main` becomes a draft under Releases. Try it, then press
  **Publish release**. Until then nobody else sees it.

Delete the variable, or set it to `true`, to go back. Any other value counts as
`false`. To be sure about a run that is already under way, cancel it too.

## One-time GitHub settings

1. **A deploy key**, so that an update can reach `main`. GitHub does not let a
   workflow's own token push upstream's history, because that history changes
   workflow files. The key works for this repository only. Without it, the
   workflow still opens the issue.

   ```sh
   ssh-keygen -t ed25519 -N "" -C upstream-updates -f ~/upstream-push-key
   ```

   - Settings, Deploy keys, Add deploy key: paste `upstream-push-key.pub` and
     tick **Allow write access**.
   - Settings, Secrets and variables, Actions, New repository secret: name
     `UPSTREAM_PUSH_KEY`, with the whole of `upstream-push-key`.
   - Delete both files.

   If `main` gets a branch rule, let deploy keys bypass it.
2. **The signing key**, below, in the secret `UPDATE_SIGNING_KEY`.
3. **The repository page token**, in the secret `REPO_ADMIN_TOKEN`. See
   [The repository page](#the-repository-page). It also turns off squash and
   rebase merging, which an update must never use.
4. Only for `AUTO_PUBLISH=false`: Settings, Actions, General, tick **Allow GitHub
   Actions to create and approve pull requests**. Without it you get an issue
   with a link that opens the pull request. Leave the default token read-only.

GitHub turns a schedule off after 60 days without activity in a public
repository, and sends an email first. Turn it on again under Actions, Upstream.

## The first release

1. Set `AUTO_PUBLISH` to `false`, so that 1.0.0 stays a draft until you tried it.
2. Complete the local history. A shallow clone (`git rev-parse
   --is-shallow-repository` says `true`) cannot be pushed to a repository that
   lacks the missing commits. Keep upstream's tags out of it:

   ```sh
   git config remote.upstream.tagOpt --no-tags
   git fetch --unshallow --no-tags upstream
   ```

3. Put the full source on `main`. It shares no history with the patch-only
   `main` that was there, so this replaces that branch. Keep the old one under
   another name first.
4. Wait for **CI** and **Release**, which run side by side. Windows minutes count double while the
   repository is private.
5. Download the MSI from the draft and try it on a real PC: play a Spotify song,
   a local file, and a playlist with both.
6. Make the repository public, then publish the draft. While it is private,
   neither `install.ps1` nor the download links work for anyone else.
   Publishing it also runs **Repository page**, which turns on private
   vulnerability reporting now that the repository is public.
7. Check that both links in `README.md` download, and that this installs it:

   ```powershell
   irm https://raw.githubusercontent.com/perscribe/spotifast-local-files/main/install.ps1 | iex
   ```

8. Delete `AUTO_PUBLISH` to let releases go out by themselves.

## A version of our own

In one commit on `main`:

- set the version in `Cargo.toml` and run `cargo check`, so `Cargo.lock` follows;
- write `packaging/release-notes/vX.Y.Z.md`, naming the Spotifast version in
  `contrib/perscribe/upstream-version`;
- add it to `CHANGELOG.md`.

To try it first, run **Release** by hand on `main` (Actions, Release, Run
workflow) before you raise the version, or set the off switch. Run by hand it is
a dry run: every check and file, as the artifact `release-files`, and no release.

A tag pushed by hand works too, and runs the checks itself. It must be on `main`
and match `Cargo.toml`:

```sh
git tag -a vX.Y.Z -m "Spotifast Local Files X.Y.Z"
git push origin vX.Y.Z
```

**Never use `git push --tags`.** Your clone may hold upstream's tags, and a
pushed upstream tag runs upstream's own release workflow in this repository.

Each release holds the MSI and the portable ZIP, `checksums.txt` and
`checksums.txt.sig`. The MSI and ZIP are there twice: under the versioned names
that the app and `install.ps1` use, and as `spotifast-local-files-windows-x64`,
which the README links to. GitHub always sends that link to the latest release,
so it never needs changing.

## When something goes wrong

- **A release failed half way.** Open the run and press **Re-run failed jobs**.
  It never leaves a half-filled draft. If its **CI on this commit** job failed,
  re-run **CI**'s failed jobs first and wait for them to pass.
- **A bad release is out.** Fix it in a higher version: installed copies do not
  go back to a lower one. Until it is ready, delete the bad release on GitHub so
  no more copies take it, but keep its tag. Never move or reuse a published tag.
- **"The history lost Spotifast"** in CI: an update was squashed or rebased. The
  message names the command that repairs it.

## Signing key

The app's updater accepts a release only with a `checksums.txt.sig` made by the
key whose public half is in `assets/update-public-key.hex`. That needs a key
pair of this fork's own, because upstream's private key is upstream's. To make one:

```sh
openssl genpkey -algorithm ed25519 -out ~/update-key.pem
openssl pkey -in ~/update-key.pem -pubout -outform DER | tail -c 32 | od -An -v -tx1 | tr -d ' \n' > assets/update-public-key.hex
```

The private key stays outside the repository. Commit the public key. Paste the whole `update-key.pem` into a repository secret
named `UPDATE_SIGNING_KEY`, keep a copy offline, and never commit it. Installed
copies trust only that key, so losing it ends their updates.

No release is made when the public key file is empty, or when the secret is
missing or does not match it. The dry run does not sign, so try the pair first (in
Git Bash, put `/usr/bin` first on `PATH`; its other openssl cannot do this):

```sh
echo test > /tmp/test.txt
UPDATE_SIGNING_KEY="$(cat ~/update-key.pem)" packaging/sign-checksums.sh /tmp/test.txt assets/update-public-key.hex
```

## Names

The display name, repository and file names appear in these places. Change them
together:

| Where | What |
| --- | --- |
| `.github/workflows/local-files-release.yml`, `env` at the top | display name, file names, install folder |
| `contrib/perscribe/common.py`, `PACKAGE` and `TARGET` | file names |
| `install.ps1`, the first lines inside the block | display name, repository, file names, install folder |
| `packaging/test-install-ps1.py`, the constants at the top and the replaced lines | repository, file names |
| `packaging/windows/` | installed name, folder, links |
| `src/updates.rs` | repository and file names the updater looks for |
| `README.md`, `packaging/release-notes/`, `packaging/winget/`, this file | links and text |
| `CHANGELOG.md`, `CONTRIBUTING.md`, `docs/install.md`, `docs/local-files.md`, `.github/SECURITY.md`, the issue and pull request templates | links and text |
| `.github/assets/logo.svg`, `SOCIAL` in `contrib/perscribe/readme/capture.py` | display name in the pictures |
| `.github/repo-page.json`, `REPOSITORY` in `contrib/perscribe/sync-repo-page.py` | repository, the About box |

## The repository page

The About box (description, website, topics) and some settings on GitHub come
from `.github/repo-page.json`. Do not change them on GitHub: the next run puts
the file's values back. To change the page, edit the file and push it to `main`.
The **Repository page** workflow then applies it. It also runs when you publish
a release yourself, such as a draft, and by hand (Actions, Repository page, Run
workflow). Releases that the workflows publish by themselves do not start it:
GitHub starts no workflow for what another workflow's token does.

Keep the description free of version numbers, so it never goes stale. Topics are
lowercase, at most 20.

The workflow's own token cannot change repository settings, so it needs a
token of yours. Without it, the workflow does nothing and says so.

- Make a fine-grained token (GitHub, Settings, Developer settings, Personal
  access tokens, Fine-grained tokens) for this repository only, with
  **Administration: Read and write**.
- Save it as the repository secret `REPO_ADMIN_TOKEN`.
- Make a new one before it expires.

To see what would change, without changing anything:

```sh
python contrib/perscribe/sync-repo-page.py --dry-run
```

Leave out `--dry-run` to apply it with your own `gh` login.

Private vulnerability reporting exists only for public repositories, so it is
turned on by the first run after the repository goes public. The social preview
picture cannot be set this way: upload it by hand under Settings, General,
Social preview.

## Winget

`packaging/winget/` holds templates that have not been submitted. See its README.
