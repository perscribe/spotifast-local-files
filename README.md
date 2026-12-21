<div align="center">

<img src=".github/assets/logo.svg" alt="" width="104" height="104">

# Spotifast Local Files

A Spotify app for Windows that also plays the music on your PC.

[![Latest release](https://img.shields.io/github/v/release/perscribe/spotifast-local-files?label=release&color=c9402b)](https://github.com/perscribe/spotifast-local-files/releases/latest) [![Windows 10 and 11, x64](https://img.shields.io/badge/Windows_10_%26_11-x64-57606a)](#install) [![MIT license](https://img.shields.io/badge/license-MIT-57606a)](LICENSE)

**[Download for Windows](https://github.com/perscribe/spotifast-local-files/releases/latest/download/spotifast-local-files-windows-x64.msi)** &nbsp;·&nbsp; [First start](#first-start) &nbsp;·&nbsp; [Local files guide](docs/local-files.md) &nbsp;·&nbsp; [Changelog](CHANGELOG.md)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/app-dark.webp">
  <img src=".github/assets/app-light.webp" alt="A playlist that mixes Spotify songs with local ones, with the queue open beside it" width="100%">
</picture>

<sub>An unofficial modified version of <a href="https://github.com/crmne/spotifast">Spotifast</a> by Carmine Paolino. Not affiliated with or endorsed by Spotify.</sub>

</div>

## Install

Download the [installer](https://github.com/perscribe/spotifast-local-files/releases/latest/download/spotifast-local-files-windows-x64.msi), or the [portable ZIP](https://github.com/perscribe/spotifast-local-files/releases/latest/download/spotifast-local-files-windows-x64.zip) if you would rather not install anything.

From PowerShell, this installs the newest version:

```powershell
irm https://raw.githubusercontent.com/perscribe/spotifast-local-files/main/install.ps1 | iex
```

Both the installed app and the portable copy update themselves. To decide yourself, turn off **Update automatically** in Settings.

It runs on 64-bit Windows 10 and later. Playing music needs Spotify Premium.

> [!NOTE]
> The builds are not code signed, so Windows may warn about an unknown publisher. [How to check a download, choose a version or uninstall](docs/install.md).

## Features

### Your files, in Your Library

Pick a folder in Settings and its songs show up as **Local Files**, with their own covers. Filter, sort and play them like any other playlist.

<p><picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/local-files-dark.webp">
  <img src=".github/assets/local-files-light.webp" alt="The Local Files page listing songs from a folder on the PC" width="100%">
</picture></p>

### One playlist, both kinds of songs

Drag a local song onto a playlist you can edit, or right-click it, and play the list straight through. Shuffle, repeat and the queue cover Spotify songs and your files together. The audio is never uploaded: Spotify only gets the song's details.

<p><picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/add-dark.webp">
  <img src=".github/assets/add-light.webp" alt="A song dragged from the Local Files page onto a playlist in the sidebar" width="100%">
</picture></p>

### Save a song in several places at once

The check beside a song lists Liked Songs and your playlists. Tick where it belongs and press Done.

<p><picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/save-in-dark.webp">
  <img src=".github/assets/save-in-light.webp" alt="The Save in checklist open beside a song" width="100%">
</picture></p>

### Now Playing, as in Spotify

The button beside **Lyrics** in the player bar opens the playing song in the right panel: a large cover, the lyrics following along, who made the song, and what plays next. Click the cover or title to go to where the song plays from, or the lyrics to open them in full.

The credits name everyone Spotify credits, as its desktop app does: who performed, wrote and produced the song, with **Show all** for the full list and **Follow** for artists. **Next in queue** lists the queue's songs with Shuffle and Repeat, and a song there can be played, dragged, or removed as in the Queue.

<p><img src="docs/assets/images/v1.1.7-now-playing.png" alt="The Now Playing view in the right panel: the credits with the people who made the song, and the next songs in the queue with Shuffle, Repeat and Open queue" width="100%"></p>

### Find Japanese names by typing romaji

Type `kaibutsu` in a playlist, Liked Songs, Local Files or library filter and it finds 怪物; `tokyo` or `toukyou` finds 東京, and `nihon` or `nippon` finds 日本. The kanji readings are built into the app, so nothing you type is sent anywhere.

<p><img src="docs/assets/images/v1.1.4-romaji.png" alt="A playlist filtered by the word hikari, showing songs whose names are written in kanji and kana" width="100%"></p>

There is also a sleep timer, undo for songs you remove from a playlist, and search that finds *Beyoncé* when you type `beyonce`. Artist, song and album names show in your language as Spotify translates them, lyrics light up line by line, or word by word when they are timed that way. The rest is Spotifast: Spotify Connect, light and dark themes, a Winamp-style mini player and MilkDrop visuals.

## First start

1. Register the app with Spotify once. The sign-in screen walks you through it.
2. Choose a player. [Soloist](https://developer.spotify.com/documentation/soloist) is Spotify's own and needs a key from Spotify's developer site. The built-in one needs a second approval in your browser.
3. Open **Settings**, find **Local Files** and choose your music folder.

Spotifast's [Getting started](https://spotifast.rocks/getting-started/) guide covers the first two steps in detail.

## Questions

**Which files can it play?** MP3 and FLAC. [More about local files](docs/local-files.md).

**Will my local songs play on my phone?** Only if the phone has its own copy of the files. Spotify syncs the playlist, not the audio.

**Can I keep the original Spotifast installed?** Yes, it installs into its own folder. Both use the same settings and sign-in, and only one runs at a time.

**Where do I report a problem?** [Here](https://github.com/perscribe/spotifast-local-files/issues/new/choose), not to Spotifast, even if you are unsure whose bug it is.

## Build

With Rust, CMake, a C++ compiler, libclang and vcpkg's GLEW installed ([details](CONTRIBUTING.md#build)):

```sh
cargo build --locked --release
```

`cargo run --features demo -- --demo` opens the app with sample data and no Spotify account.

## Credits

[Spotifast](https://github.com/crmne/spotifast) is the work of Carmine Paolino and its contributors. This version is based on 0.18.0 and adds the local files and playlist features above. If you enjoy it, [sponsor the original author](https://github.com/sponsors/crmne).

It builds on [librespot](https://github.com/librespot-org/librespot), [egui](https://www.egui.rs), [fastframe](https://fastframe.dev), the [Inter](https://rsms.me/inter/) typeface and [Lucide](https://lucide.dev) icons. Romaji search reads kanji with the Unicode Consortium's [Unihan database](https://www.unicode.org/reports/tr38/), © Unicode, Inc., under the [Unicode License v3](assets/readings/LICENSE-Unicode.txt). The covers and local songs in the screenshots are made up.

Released under the [MIT License](LICENSE). Spotify is a trademark of Spotify AB.
