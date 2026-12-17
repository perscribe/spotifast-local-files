---
title: Installing
description: Install, check, update and remove Spotifast Local Files.
---

# Installing

Spotifast Local Files needs Windows 10 or later on a 64-bit Intel or AMD PC.
Every version is on the
[releases page](https://github.com/perscribe/spotifast-local-files/releases).

## Installer

Run the `.msi` from the latest release. It installs for your Windows account and
needs no administrator rights.

The file is not code signed, so Windows may say the publisher is unknown. To
check that the download is intact, compare its hash with the line for that file
in `checksums.txt` from the same release:

```powershell
Get-FileHash .\spotifast-local-files-v1.0.0-x86_64-pc-windows-msvc.msi
```

## Portable ZIP

Unpack it anywhere and run `spotifast.exe`. Settings and other data stay in the
`spotifast-data` folder beside it.

## PowerShell

```powershell
irm https://raw.githubusercontent.com/perscribe/spotifast-local-files/main/install.ps1 | iex
```

This installs the newest release, or updates to it. It checks the installer
against `checksums.txt` first and stops if they differ. Quit the app before you
run it. Some antivirus programs block commands of this form; use the installer
if yours does.

To install a chosen version:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/perscribe/spotifast-local-files/main/install.ps1))) -Version 1.0.0
```

## Remove it

Quit the app, then uninstall it in **Settings > Apps > Installed apps**. Your
settings and caches stay in these folders until you delete them:

```
%APPDATA%\paolino\spotifast
%LOCALAPPDATA%\paolino\spotifast
```

The original Spotifast uses the same two folders. Keep them if you still use it.
