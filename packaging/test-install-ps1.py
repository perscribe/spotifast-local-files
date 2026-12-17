#!/usr/bin/env python3
"""Runs install.ps1 against a stand-in GitHub and a stand-in msiexec.

Usage: python packaging/test-install-ps1.py [-v]

Windows only. Each test serves a copy of install.ps1 whose addresses, install
folder and msiexec path point at this test, and runs it as people do, with
"irm ... | iex". Nothing is installed and no real Spotifast is touched. It uses
every PowerShell it finds: Windows PowerShell, pwsh on PATH, and the one named
by the PWSH environment variable.
"""

import hashlib
import http.server
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest
import uuid

sys.dont_write_bytecode = True
if sys.platform == "win32":
    import winreg

SCRIPT = (Path(__file__).resolve().parent.parent / "install.ps1").read_text(encoding="ascii")
REPO = "perscribe/spotifast-local-files"
LATEST = f"/repos/{REPO}/releases/latest"
MSI = b"not really an installer" * 1000
SHELLS = [path for path in dict.fromkeys([
    shutil.which("powershell"),
    # A 32-bit shell sees less of 64-bit processes.
    shutil.which("powershell", path=str(Path(os.environ.get("SystemRoot", ""), "SysWOW64", "WindowsPowerShell", "v1.0"))),
    os.environ.get("PWSH"), shutil.which("pwsh"),
]) if path]


def msi_name(tag):
    return f"spotifast-local-files-{tag}-x86_64-pc-windows-msvc.msi"


def release(tag, manifest=None, msi=MSI):
    """The files of one release, as the server's paths."""
    base = f"/{REPO}/releases/download/{tag}"
    if manifest is None:
        manifest = f"{'0' * 64}  another-file.zip\n{hashlib.sha256(MSI).hexdigest()}  {msi_name(tag)}\n"
    return {f"{base}/checksums.txt": manifest.encode(), f"{base}/{msi_name(tag)}": msi}


class Server(http.server.ThreadingHTTPServer):
    def __init__(self, routes):
        self.routes = routes
        self.requests = []
        super().__init__(("127.0.0.1", 0), Handler)


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.server.requests.append(self.path)
        answer = self.server.routes.get(self.path, 404)
        status, body = (answer, b"{}") if isinstance(answer, int) else (200, answer)
        self.send_response(status)
        text = self.path.endswith(".ps1")
        self.send_header("Content-Type", "text/plain; charset=utf-8" if text else "application/octet-stream")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


class Result:
    def __init__(self, process, requests, installs, leftovers, kept_log):
        self.output = process.stdout + process.stderr
        self.code = process.returncode
        self.requests = requests
        self.installs = installs
        self.leftovers = leftovers
        self.kept_log = kept_log


def run(shell, routes, version=None, exit_code=0, offline=False, running=False, processor=None, edits=(), before="",
        folder=None, placed=True):
    with tempfile.TemporaryDirectory(prefix="spotifast install test ") as directory:
        root = Path(directory)
        temp = root / "temp"
        temp.mkdir()
        # Where the program goes: the default folder, or one chosen earlier.
        programs = root / (folder or "default")
        programs.mkdir()
        key = f"Software\\spotifast-install-test-{uuid.uuid4().hex}"
        stub = root / "msiexec.cmd"
        # Records its arguments, checks the package is there, writes a log.
        stub.write_text(
            f'@echo %*>>"{root}\\calls.txt"\n@if exist "%~2" echo present>>"{root}\\calls.txt"\n'
            f'@echo details>"%~6"\n'
            + (f'@if not exist "{programs}\\spotifast.exe" echo program>"{programs}\\spotifast.exe"\n' if placed else "")
            + f"@exit /b {exit_code}\n"
        )
        server = Server(dict(routes))
        threading.Thread(target=server.serve_forever, daemon=True).start()
        base = f"http://127.0.0.1:{server.server_port}"
        # Nothing listens on port 9 here: a refused connection, as when offline.
        remote = "http://127.0.0.1:9" if offline else base
        script = SCRIPT
        for old, new in (
            ("$GitHub = 'https://github.com'", f"$GitHub = '{remote}'"),
            ("$GitHubApi = 'https://api.github.com'", f"$GitHubApi = '{remote}'"),
            ("$Msiexec = Join-Path $env:SystemRoot 'System32\\msiexec.exe'", f"$Msiexec = '{stub}'"),
            ("$InstallFolder = Join-Path $env:LOCALAPPDATA 'Programs\\Spotifast-local-files'", f"$InstallFolder = '{root / 'default'}'"),
            ("$InstallerKey = 'HKCU:\\Software\\Spotifast-local-files\\Installer'", f"$InstallerKey = 'HKCU:\\{key}'"),
            *edits,
        ):
            if script.count(old) != 1:
                raise AssertionError(f"install.ps1 no longer contains this once: {old}")
            script = script.replace(old, new)
        server.routes["/install.ps1"] = script.encode("ascii")

        if version is None:
            command = f"irm {base}/install.ps1 | iex"
        else:
            command = f"& ([scriptblock]::Create((irm {base}/install.ps1))) -Version '{version}'"
        # "still here" proves the script did not end the shell it ran in.
        driver = root / "driver.ps1"
        driver.write_text(f"{before}\n{command}\n\"still here, code $LASTEXITCODE\"\nexit $LASTEXITCODE\n")
        environment = dict(os.environ, TEMP=str(temp), TMP=str(temp))
        # Windows PowerShell must not load the modules of a newer one.
        environment.pop("PSModulePath", None)
        if processor:
            environment["PROCESSOR_ARCHITECTURE"] = processor
            environment.pop("PROCESSOR_ARCHITEW6432", None)
        sleeper = None
        try:
            if folder:
                with winreg.CreateKey(winreg.HKEY_CURRENT_USER, key) as chosen:
                    winreg.SetValueEx(chosen, "InstallFolder", 0, winreg.REG_SZ, f"{programs}\\")
            if running:
                # Any console program will do; it is hidden and ends below.
                shutil.copy2(Path(os.environ["SystemRoot"], "System32", "ping.exe"), programs / "spotifast.exe")
                sleeper = subprocess.Popen(
                    [programs / "spotifast.exe", "-n", "120", "127.0.0.1"],
                    stdout=subprocess.DEVNULL, creationflags=subprocess.CREATE_NO_WINDOW,
                )
            process = subprocess.run(
                [shell, "-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", driver],
                capture_output=True, text=True, errors="replace", timeout=120, env=environment,
                creationflags=subprocess.CREATE_NO_WINDOW,
            )
        finally:
            if folder:
                winreg.DeleteKey(winreg.HKEY_CURRENT_USER, key)
            if sleeper:
                sleeper.kill()
                sleeper.wait()
            server.shutdown()
            server.server_close()
        calls = root / "calls.txt"
        installs = calls.read_text().splitlines() if calls.exists() else []
        log = temp / "spotifast-local-files-install.log"
        leftovers = [path.name for path in temp.iterdir() if path.name.startswith("spotifast-local-files-") and path != log]
        requests = [path for path in server.requests if path != "/install.ps1"]
        return Result(process, requests, installs, leftovers, log.exists())


@unittest.skipUnless(sys.platform == "win32", "install.ps1 is for Windows")
class InstallScript(unittest.TestCase):
    def each(self, *args, **kwargs):
        self.assertTrue(SHELLS, "no PowerShell found")
        for shell in SHELLS:
            with self.subTest(shell=shell):
                result = run(shell, *args, **kwargs)
                self.assertIn("still here", result.output)
                self.assertEqual(result.leftovers, [], "temporary files were left behind")
                yield result

    def refused(self, text, *args, installs=False, **kwargs):
        for result in self.each(*args, **kwargs):
            self.assertEqual(result.code, 1, result.output)
            self.assertIn("was not installed.", result.output)
            # The console wraps long lines when output is redirected in 5.1.
            self.assertIn(text.replace(" ", ""), "".join(result.output.split()))
            self.assertNotIn("CategoryInfo", result.output)
            self.assertEqual(bool(result.installs), installs, result.installs)
            yield result

    def newest(self, tag="v1.2.3", **kwargs):
        return {LATEST: json.dumps({"tag_name": tag, "assets": []}).encode(), **release(tag, **kwargs)}

    def test_the_newest_release_is_checked_and_installed_quietly(self):
        for result in self.each(self.newest()):
            self.assertEqual(result.code, 0, result.output)
            self.assertIn("1.2.3 is installed", result.output)
            self.assertEqual(len(result.installs), 2, result.installs)
            self.assertRegex(result.installs[0], r'^/i ".*' + msi_name("v1.2.3") + r'" /qn /norestart /l\*v ".*install\.log"\s*$')
            self.assertEqual(result.installs[1], "present")
            self.assertEqual(len(result.requests), 3)

    def test_a_chosen_version_is_installed_without_asking_for_the_newest(self):
        for version in ("1.1.0", "v1.1.0"):
            for result in self.each({**self.newest(), **release("v1.1.0")}, version=version):
                self.assertEqual(result.code, 0, result.output)
                self.assertNotIn(LATEST, result.requests)
                self.assertIn(msi_name("v1.1.0"), result.installs[0])

    def test_a_manifest_in_binary_mode_is_read_too(self):
        manifest = f"{hashlib.sha256(MSI).hexdigest().upper()} *{msi_name('v1.2.3')}\r\n"
        for result in self.each(self.newest(manifest=manifest)):
            self.assertEqual(result.code, 0, result.output)

    def test_a_restart_is_mentioned(self):
        for result in self.each(self.newest(), exit_code=3010):
            self.assertEqual(result.code, 0, result.output)
            self.assertIn("Restart Windows", result.output)

    def test_a_changed_download_is_never_installed(self):
        list(self.refused("does not match its published checksum", self.newest(msi=MSI + b"!")))

    def test_a_manifest_without_the_file_is_refused(self):
        digest = hashlib.sha256(MSI).hexdigest()
        line = f"{digest}  {msi_name('v1.2.3')}\n"
        for manifest in (f"{digest}  other.msi\n", f"{digest}  x{msi_name('v1.2.3')}\n", line + line, ""):
            list(self.refused("exactly once", self.newest(manifest=manifest)))

    def test_no_release_yet(self):
        list(self.refused("There is no published release of Spotifast Local Files yet", {}))

    def test_an_unknown_version(self):
        list(self.refused("There is no complete release v9.9.9", self.newest(), version="9.9.9"))

    def test_text_that_is_no_version(self):
        for version in ("newest", "1.0", "1.0.0/../../x"):
            for result in self.refused("is not a version", self.newest(), version=version):
                self.assertEqual(result.requests, [])

    def test_a_release_without_its_files(self):
        list(self.refused("The files of release v1.2.3 are missing", {LATEST: b'{"tag_name":"v1.2.3"}'}))

    def test_an_answer_without_a_release(self):
        for answer in (b"{}", b"<html>", b'{"tag_name":"nightly"}'):
            list(self.refused("did not name the newest release", {LATEST: answer}))

    def test_offline(self):
        list(self.refused("Check your internet connection", {}, offline=True))

    def test_rate_limited_and_server_errors(self):
        list(self.refused("refusing requests from this network for now (HTTP 403)", {LATEST: 403}))
        list(self.refused("answered with HTTP 503", {LATEST: 503}))

    def test_another_processor(self):
        for result in self.refused("This PC reports ARM64", self.newest(), processor="ARM64"):
            self.assertEqual(result.requests, [])

    def test_an_old_windows(self):
        edit = ("[Environment]::OSVersion.Version.Build", "9600")
        for result in self.refused("needs Windows 10 or later", self.newest(), edits=[edit]):
            self.assertEqual(result.requests, [])

    def test_a_running_copy_is_not_closed(self):
        for result in self.refused("is running. Quit it first", self.newest(), running=True):
            self.assertEqual(result.requests, [])

    def test_a_running_copy_in_a_chosen_folder_is_not_closed(self):
        for result in self.refused("is running. Quit it first", self.newest(), running=True, folder="chosen"):
            self.assertEqual(result.requests, [])

    def test_a_listed_version_whose_program_is_gone_is_not_called_installed(self):
        list(self.refused("its program is missing", self.newest(), installs=True, placed=False))

    def test_windows_installer_errors(self):
        for code, text in ((1602, "cancelled"), (1618, "another installation"), (1625, "policy on this PC"), (1603, "(code 1603)")):
            for result in self.refused(text, self.newest(), installs=True, exit_code=code):
                self.assertEqual(result.kept_log, code == 1603)

    def test_the_shell_that_ran_it_is_left_as_it_was(self):
        before = (
            "Set-StrictMode -Version Latest\n$ErrorActionPreference = 'Continue'\n$folder = 'mine'\n$Version = 'mine too'\n"
            "$tls = [Net.ServicePointManager]::SecurityProtocol\n"
        )
        after = (
            "\"kept: $folder $Version $ErrorActionPreference $ProgressPreference "
            "$($tls -eq [Net.ServicePointManager]::SecurityProtocol) "
            "$(Test-Path function:Install-Release)\""
        )
        for result in self.each(self.newest(), before=before, edits=[("} @args\n", "} @args\n" + after + "\n")]):
            self.assertEqual(result.code, 0, result.output)
            self.assertIn("kept: mine mine too Continue Continue True False", result.output)


class Script(unittest.TestCase):
    def test_it_never_touches_windows_protections_or_ends_the_shell(self):
        code = SCRIPT.split("#>", 1)[1].lower()
        for word in ("unblock-file", "zone.identifier", "executionpolicy", "mppreference", "smartscreen", "runas", "http://"):
            self.assertNotIn(word, code)
        self.assertNotRegex(code, r"(?m)^\s*exit\b|;\s*exit\b|\{\s*exit\b")


if __name__ == "__main__":
    unittest.main()
