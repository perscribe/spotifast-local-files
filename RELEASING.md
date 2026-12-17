# Releasing this fork

These steps are for `perscribe/spotifast-local-files`. The release sections in
`AGENTS.md` and `PACKAGING.md` describe upstream Spotifast and do not apply.

Releases are Windows x64 only, tagged `vX.Y.Z`. The version is this fork's own;
the release notes say which Spotifast it is based on. A suffix
(`v1.1.0-rc1`) makes a pre-release, which `install.ps1` never picks by itself.

## Before the first release

Once, by the owner:

1. Complete the local history. A shallow clone (`git rev-parse
   --is-shallow-repository` says `true`) cannot be pushed to a repository that
   lacks the missing commits. Keep upstream's tags out of it:

   ```sh
   git config remote.upstream.tagOpt --no-tags
   git fetch --unshallow --no-tags upstream
   ```

2. Put the full source on `main`. It shares no history with the patch-only
   `main` that was there, so this replaces that branch. Keep the old one under
   another name first.
3. Add the signing key (below), if the app should update itself.
4. Do the release steps below up to the dry run while the repository is still
   private. Windows minutes count double there.
5. Make the repository public before publishing the release. Until it is,
   neither `install.ps1` nor the download links work for anyone else.

## Each release

1. On `main`, in one commit:
   - set the version in `Cargo.toml` and run `cargo check`, so `Cargo.lock` follows;
   - write `packaging/release-notes/vX.Y.Z.md`. Name the Spotifast version it is
     based on, and check that it is in: `git log --oneline --grep "Merge upstream"`.
2. Push `main` and wait for **CI** to pass.
3. Run **Release** by hand on `main` (Actions, Release, Run workflow). This is a
   dry run. It stops if the notes are missing, runs the tests, builds and installs the package, and creates no release. Download its
   artifact and try the MSI on a real PC: play a Spotify song, a local file,
   and a playlist with both.
4. Tag that commit and push that one tag. If the first command says the tag
   exists, stop: it may be upstream's.

   ```sh
   git tag -a vX.Y.Z -m "Spotifast Local Files X.Y.Z"
   git push origin vX.Y.Z
   ```

   **Never use `git push --tags`.** Your clone may hold upstream's tags, and a
   pushed upstream tag runs upstream's own release workflow in this repository.
5. The tag builds everything again and leaves a **draft** release. Open it under
   Releases, check the notes and the files, then choose **Publish release**.
   Until then nobody else sees it and `install.ps1` does not find it.
6. Point the two download links in `README.md` at the new version and push. Not
   earlier: they would lead nowhere while the release is a draft.
7. Check that both links download, and that this installs the new version:

   ```powershell
   irm https://raw.githubusercontent.com/perscribe/spotifast-local-files/main/install.ps1 | iex
   ```

Each release holds the MSI, the portable ZIP and `checksums.txt`, plus
`checksums.txt.sig` when the signing key is set.

If the workflow fails after the tag was pushed, and nothing was published,
delete any draft and the tag (`git push origin :refs/tags/vX.Y.Z`,
`git tag -d vX.Y.Z`), fix `main`, and tag again. Never move or reuse a published
tag: make a new version instead.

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

While the public key file is empty, releases are made unsigned and the app only
announces them. Once it holds a key, the workflow stops if the secret is missing
or does not match. The dry run does not sign, so try the pair before tagging (in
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
| `install.ps1`, the first lines inside the block | display name, repository, file names, install folder |
| `packaging/test-install-ps1.py`, the constants at the top and the replaced lines | repository, file names |
| `packaging/windows/` | installed name, folder, links |
| `src/updates.rs` | repository and file names the updater looks for |
| `README.md`, `packaging/release-notes/`, `packaging/winget/`, this file | links and text |
| `CHANGELOG.md`, `CONTRIBUTING.md`, `docs/install.md`, `docs/local-files.md`, `.github/SECURITY.md`, the issue and pull request templates | links and text |
| `.github/assets/logo.svg`, `SOCIAL` in `contrib/perscribe/readme/capture.py` | display name in the pictures |

## Winget

`packaging/winget/` holds templates that have not been submitted. See its README.
