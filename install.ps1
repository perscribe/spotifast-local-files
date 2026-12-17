<#
.SYNOPSIS
Installs or updates Spotifast Local Files for the current Windows user.

.DESCRIPTION
  irm https://raw.githubusercontent.com/perscribe/spotifast-local-files/main/install.ps1 | iex

Finds the newest published release, downloads its Windows Installer package
and checksums.txt from GitHub over HTTPS, stops unless the SHA-256 matches,
and installs it quietly. It needs no administrator rights, changes no Windows
protection, and removes its temporary files. Works in Windows PowerShell 5.1
and in PowerShell 7.

A chosen version instead of the newest:
  & ([scriptblock]::Create((irm https://raw.githubusercontent.com/perscribe/spotifast-local-files/main/install.ps1))) -Version 1.0.0

It never calls exit, which would close the window that "iex" runs in. After it,
$LASTEXITCODE is 0 when Spotifast was installed and 1 when it was not.

.PARAMETER Version
The release to install, such as 1.0.0. The newest one when left out.
#>

# A scope of its own, so nothing here stays behind in the shell that ran it. The
# arguments pass through $args: a param block out here would, under iex, replace
# a $Version the shell already had.
& {
    param([string]$Version)

    $DisplayName = 'Spotifast Local Files'
    $Repository = 'perscribe/spotifast-local-files'
    $Package = 'spotifast-local-files'
    $Target = 'x86_64-pc-windows-msvc'
    $InstallFolder = Join-Path $env:LOCALAPPDATA 'Programs\Spotifast-local-files'
    $InstallerKey = 'HKCU:\Software\Spotifast-local-files\Installer'
    $GitHub = 'https://github.com'
    $GitHubApi = 'https://api.github.com'
    $Msiexec = Join-Path $env:SystemRoot 'System32\msiexec.exe'
    $ReleasesPage = "https://github.com/$Repository/releases"

    Set-StrictMode -Off
    $ErrorActionPreference = 'Stop'
    # The progress bar makes large downloads many times slower in 5.1.
    $ProgressPreference = 'SilentlyContinue'
    $versionPattern = '^v?(\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?)$'

    function Assert-System {
        if ([Environment]::OSVersion.Platform -ne 'Win32NT') {
            throw "$DisplayName is only built for Windows. Spotifast itself also runs on macOS and Linux: https://spotifast.rocks"
        }
        $build = [Environment]::OSVersion.Version.Build
        if ($build -lt 10240) {
            throw "$DisplayName needs Windows 10 or later. This is Windows build $build."
        }
        # A 32-bit shell on 64-bit Windows names the real processor in the first one.
        $processor = $env:PROCESSOR_ARCHITEW6432
        if (-not $processor) { $processor = $env:PROCESSOR_ARCHITECTURE }
        if ($processor -ne 'AMD64') {
            throw "$DisplayName is only built for 64-bit Intel and AMD PCs (x64). This PC reports $processor."
        }
    }

    # Where the package puts the program: the folder chosen in an earlier
    # installation, which it remembers, or the default one.
    function Get-Program {
        $folder = (Get-ItemProperty -LiteralPath $InstallerKey -ErrorAction SilentlyContinue).InstallFolder
        if (-not $folder) { $folder = $InstallFolder }
        Join-Path $folder 'spotifast.exe'
    }

    # The package would close a running copy without asking. Windows refuses to
    # open a running program for writing; a 32-bit shell cannot see the path of
    # a 64-bit process, so the list of processes would not do.
    function Assert-NotRunning {
        $program = Get-Program
        if (-not (Test-Path -LiteralPath $program)) { return }
        try {
            [IO.File]::Open($program, 'Open', 'ReadWrite', 'ReadWrite, Delete').Dispose()
        } catch {
            if ($_.Exception.GetBaseException() -is [UnauthorizedAccessException]) {
                throw "This account cannot replace $program. Check the file's permissions."
            }
            throw "$DisplayName is running. Quit it first (look in the notification area by the clock too), then run this again."
        }
    }

    # One request. A failure becomes a sentence; $NotFound is the one for a 404.
    function Invoke-Download([string]$Uri, [string]$OutFile, [string]$NotFound) {
        try {
            Invoke-WebRequest -Uri $Uri -OutFile $OutFile -UseBasicParsing
        } catch {
            $status = 0
            if ($_.Exception.Response) { $status = [int]$_.Exception.Response.StatusCode }
            if ($status -eq 404) { throw $NotFound }
            if ($status -eq 403 -or $status -eq 429) {
                throw "GitHub is refusing requests from this network for now (HTTP $status). Try again in an hour, or download the installer from $ReleasesPage"
            }
            if ($status -ge 400) { throw "GitHub answered with HTTP $status for $Uri. Try again later." }
            throw "Could not download $Uri. Check your internet connection. ($($_.Exception.Message))"
        }
    }

    function Get-Sha256([string]$Path) {
        $algorithm = [Security.Cryptography.SHA256]::Create()
        $stream = [IO.File]::OpenRead($Path)
        try {
            return [BitConverter]::ToString($algorithm.ComputeHash($stream)).Replace('-', '')
        } finally {
            $stream.Dispose()
            $algorithm.Dispose()
        }
    }

    function Install-Release([string]$Folder) {
        if ($Version) {
            if ($Version -notmatch $versionPattern) { throw "'$Version' is not a version. Use one such as 1.0.0." }
            $tag = 'v' + $Matches[1]
            $missing = "There is no complete release $tag. See $ReleasesPage"
        } else {
            # GitHub's "latest" is the newest published one: no draft, no pre-release.
            Write-Host "Looking for the newest $DisplayName..."
            $answer = Join-Path $Folder 'latest.json'
            Invoke-Download "$GitHubApi/repos/$Repository/releases/latest" $answer "There is no published release of $DisplayName yet. See $ReleasesPage"
            $tag = $null
            try { $tag = ([IO.File]::ReadAllText($answer) | ConvertFrom-Json).tag_name } catch { $tag = $null }
            if (-not $tag -or $tag -notmatch $versionPattern) {
                throw "GitHub did not name the newest release. Try again later, or see $ReleasesPage"
            }
            $missing = "The files of release $tag are missing. See $ReleasesPage"
        }

        $file = "$Package-$tag-$Target.msi"
        $base = "$GitHub/$Repository/releases/download/$tag"
        $checksums = Join-Path $Folder 'checksums.txt'
        $installer = Join-Path $Folder $file
        Invoke-Download "$base/checksums.txt" $checksums $missing

        # sha256sum lines: the digest, a space, a space or *, the exact name.
        $expected = @(
            foreach ($line in [IO.File]::ReadAllLines($checksums)) {
                if ($line -match '^([0-9A-Fa-f]{64}) [ *](.+)$' -and $Matches[2] -ceq $file) { $Matches[1] }
            }
        )
        if ($expected.Count -ne 1) { throw "checksums.txt of $tag does not list $file exactly once, so the download cannot be checked." }

        Write-Host "Downloading $DisplayName $($tag.Substring(1))..."
        Invoke-Download "$base/$file" $installer $missing
        $actual = Get-Sha256 $installer
        if ($actual -ne $expected[0]) {
            throw "The download does not match its published checksum.`n  expected $($expected[0].ToUpperInvariant())`n  got      $actual"
        }
        Write-Host 'The checksum matches.'

        # Again: a download is long enough to have opened Spotifast.
        Assert-NotRunning
        Write-Host 'Installing...'
        $log = Join-Path $Folder 'install.log'
        $process = Start-Process -FilePath $Msiexec -ArgumentList "/i `"$installer`" /qn /norestart /l*v `"$log`"" -NoNewWindow -Wait -PassThru
        $code = $process.ExitCode
        if ($code -eq 0 -or $code -eq 3010) {
            # Windows Installer leaves a version it already lists as it is, even
            # when its program has been deleted.
            if ($code -eq 0 -and -not (Test-Path -LiteralPath (Get-Program))) {
                throw "Windows already lists $DisplayName $($tag.Substring(1)), but its program is missing. Uninstall it in Settings > Apps, then run this again."
            }
            Write-Host "$DisplayName $($tag.Substring(1)) is installed. Open it from the Start menu." -ForegroundColor Green
            if ($code -eq 3010) { Write-Host 'Restart Windows to finish the installation.' }
            return
        }

        if ($code -eq 1602) { throw 'The installation was cancelled.' }
        if ($code -eq 1618) { throw 'Windows is busy with another installation. Wait for it to finish, then run this again.' }
        if ($code -eq 1625) { throw 'A policy on this PC does not allow this installation. Ask whoever manages it.' }
        $kept = ''
        if (Test-Path -LiteralPath $log) {
            $keptLog = Join-Path ([IO.Path]::GetTempPath()) "$Package-install.log"
            Copy-Item -LiteralPath $log -Destination $keptLog -Force
            $kept = " The log is $keptLog"
        }
        throw "Windows Installer could not install $file (code $code). A newer version may already be installed.$kept"
    }

    $protocols = [Net.ServicePointManager]::SecurityProtocol
    $folder = $null
    $global:LASTEXITCODE = 1
    try {
        Assert-System
        Assert-NotRunning
        # Windows PowerShell 5.1 may be set up without TLS 1.2, which GitHub needs.
        if ($PSVersionTable.PSVersion.Major -lt 6 -and [int]$protocols -ne 0) {
            [Net.ServicePointManager]::SecurityProtocol = $protocols -bor [Net.SecurityProtocolType]::Tls12
        }
        $folder = Join-Path ([IO.Path]::GetTempPath()) ("$Package-" + [Guid]::NewGuid().ToString('N'))
        New-Item -ItemType Directory -Path $folder | Out-Null
        Install-Release $folder
        $global:LASTEXITCODE = 0
    } catch {
        Write-Host "$DisplayName was not installed." -ForegroundColor Red
        Write-Host $_.Exception.Message -ForegroundColor Red
    } finally {
        [Net.ServicePointManager]::SecurityProtocol = $protocols
        if ($folder -and (Test-Path -LiteralPath $folder)) {
            Remove-Item -LiteralPath $folder -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
} @args
