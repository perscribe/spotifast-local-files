# Contributing

Bug reports and focused pull requests are welcome.

This is a modified version of [Spotifast](https://github.com/crmne/spotifast).
It adds local files, mixed playlists and a few playlist tools, for Windows.
Improvements to anything else usually belong in Spotifast, where more people get
them. Do not report problems with this version there.

## Issues

Search the open issues, then use a form. For a bug, the steps and the log matter
most.

A few things are out of scope, as they are in Spotifast: playing Spotify songs
from another source, getting around DRM, playback without Premium, an embedded
browser, and telemetry. [What Spotify allows](docs/_reference/what-spotify-allows.md)
lists what its interfaces can and cannot do.

## Build

You need:

- Rust 1.98 or later; `rust-toolchain.toml` picks the version
- Visual Studio 2022 C++ tools, CMake and LLVM (for libclang)
- [vcpkg](https://vcpkg.io) with `glew:x64-windows-static`, and
  `VCPKG_INSTALLATION_ROOT` pointing at it

```sh
cargo build --locked --release
cargo run --features demo -- --demo    # sample data, no account
```

The native libraries are for MilkDrop. Without CMake, Clang and vcpkg, build
with `--no-default-features` to leave it out.

## Pull requests

- One change per pull request. Say why it is needed and how you tested it.
- Add a test for behaviour that could break again.
- Keep network and disk work off the UI thread.
- Understand every line you submit, however it was written.

### Settings

Ask in an issue before adding a setting. A good default or a shortcut is usually
better.

### Visual reviews

For a change people can see, attach before and after screenshots in light and
dark to the pull request. Use demo mode so they hold no account data. Do not
commit them.

### Dependencies

Dependencies come from crates.io or from repositories under `github.com/crmne/`.
Send a dependency fix to its own project.

### Checks

```sh
cargo fmt --all --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-targets --all-features
python .github/scripts/check-dependency-sources.py
python .github/scripts/check-review-evidence.py
```

The code must still compile for macOS and Linux, so that Spotifast's releases
keep merging cleanly. [`contrib/perscribe`](contrib/perscribe/README.md) describes
that merge.

### README images

The screenshots and social preview in `.github/assets/` are made by one command,
with invented songs and covers:

```sh
python contrib/perscribe/readme/capture.py
```

It needs Pillow, ffmpeg and Microsoft Edge, and opens no visible window.

Contributions are licensed under the [MIT License](LICENSE).
