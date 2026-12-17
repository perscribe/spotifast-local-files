"""Install, update and remove disposable copies of the Windows Installer package.

Usage: python packaging/windows/test-msi.py [-v]

Runs on Windows with what build-msi.py needs (WiX 5 and the MSVC tools for
this machine, which also build a harmless stand-in for spotifast.exe that
never reaches Spotify). Every package it builds has an identity of its own:
another upgrade code, link scheme, registry keys, folder and shortcut names,
so nothing it does can touch a real Spotifast installation. The package with
the real identity is only built and read, never installed.

With UPDATE_DRILL set to the program `cargo test --test update_drill --no-run`
names, installed copies also update themselves, from a release on this computer
signed with a made-up key (tests/update_drill.rs).
"""

from pathlib import Path
import ctypes
import importlib.util
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
import uuid

if sys.platform == "win32":
    import winreg

sys.dont_write_bytecode = True

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
spec = importlib.util.spec_from_file_location("build_msi", HERE / "build-msi.py")
build_msi = importlib.util.module_from_spec(spec)
spec.loader.exec_module(build_msi)

IDENTITY = "SpotifastTest" + uuid.uuid4().hex[:8]
DISPLAY_NAME = f"{IDENTITY} Display"
SCHEME = IDENTITY.lower()
UPGRADE_CODE = "{%s}" % str(uuid.uuid4()).upper()


def identity(name, display_name, upgrade_code, upstream):
    """Every value that tells one package from another. They share the link
    scheme, as every Spotify client does. UPSTREAM is the one whose folder
    the package keeps out of."""
    return [
        f"Identity={name}",
        f"DisplayName={display_name}",
        f"LinkScheme={SCHEME}",
        f"UpstreamIdentity={upstream}",
        f"UpgradeCode={upgrade_code}",
        "ProgramComponent={%s}" % str(uuid.uuid4()).upper(),
    ]


# A second program from the same sources, as upstream's Spotifast is to the mod.
OTHER = "SpotifastOther" + uuid.uuid4().hex[:8]
OTHER_UPGRADE_CODE = "{%s}" % str(uuid.uuid4()).upper()
DEFINES = identity(IDENTITY, DISPLAY_NAME, UPGRADE_CODE, OTHER)
# Upstream's identity, which the mod's package must never mention: its package's
# UpgradeCode and program component, and its Inno Setup program's AppId.
UPSTREAM = (
    "3DFFED43-88FE-4A31-9461-50BE03094316",
    "8EC6378E-B3EB-41F9-873B-01AE4466E5EE",
    "FCED1EA0-EBF5-4C32-BA3B-A3AD724BACC3",
)
INSTALLER = rf"Software\{IDENTITY}\Installer"
LINK_COMMAND = rf"Software\Classes\{SCHEME}\shell\open\command"
LINK_CHOICE = rf"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\{SCHEME}"
OWN_LINK_COMMAND = rf"Software\Classes\{IDENTITY}.spotify\shell\open\command"
FIRST, SECOND = "1.0.0", "1.0.1"
FILES = {"spotifast.exe", "README.md", "LICENSE", "spotifast-installer.txt"}

DRILL = os.environ.get("UPDATE_DRILL")

PAYLOAD_SOURCE = r"""
#include <stdio.h>
#include <windows.h>
/* Says it is running, then waits to be ended. */
int wmain(int argc, wchar_t **argv)
{
    FILE *ready = argc > 1 ? _wfopen(argv[1], L"w") : NULL;
    if (ready) {
        fputs("ready", ready);
        fclose(ready);
    }
    for (;;) {
        Sleep(INFINITE);
    }
}
"""


def architecture():
    """What the MSVC environment builds for, as build-msi.py names it."""
    target = os.environ.get("VSCMD_ARG_TGT_ARCH", "").lower()
    if target in ("x64", "arm64"):
        return "amd64" if target == "x64" else "arm64"
    return "arm64" if os.environ.get("PROCESSOR_ARCHITECTURE", "").upper() == "ARM64" else "amd64"


def build_payload(folder, version):
    """A stand-in spotifast.exe carrying VERSION in its version resource."""
    folder.mkdir(parents=True)
    numbers = version.replace(".", ",") + ",0"
    (folder / "payload.c").write_text(PAYLOAD_SOURCE)
    (folder / "payload.rc").write_text(f"""1 VERSIONINFO
FILEVERSION {numbers}
PRODUCTVERSION {numbers}
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "FileVersion", "{version}"
      VALUE "ProductName", "Spotifast test stand-in"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
""")
    for command in (
        ["rc", "/nologo", "/fo", "payload.res", "payload.rc"],
        ["cl", "/nologo", "/O1", "payload.c", "payload.res", "/Fespotifast.exe"],
    ):
        subprocess.run(command, cwd=folder, check=True, timeout=120)
    payload = folder / "payload"
    payload.mkdir()
    shutil.copy2(folder / "spotifast.exe", payload)
    for name in ("README.md", "LICENSE"):
        shutil.copy2(REPO / name, payload)
    shutil.copy2(HERE / "spotifast-installer.txt", payload)
    return payload


def read_log(path):
    data = path.read_bytes() if path.exists() else b""
    return data.decode("utf-16" if data.startswith(b"\xff\xfe") else "mbcs", errors="replace")


def value(key, name=""):
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, key) as handle:
            return winreg.QueryValueEx(handle, name)[0]
    except FileNotFoundError:
        return None


def key_exists(key):
    try:
        winreg.OpenKey(winreg.HKEY_CURRENT_USER, key).Close()
        return True
    except FileNotFoundError:
        return False


def set_value(key, name, data):
    with winreg.CreateKey(winreg.HKEY_CURRENT_USER, key) as handle:
        winreg.SetValueEx(handle, name, 0, winreg.REG_SZ, data)


def delete_tree(key):
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, key) as handle:
            while True:
                try:
                    child = winreg.EnumKey(handle, 0)
                except OSError:
                    break
                delete_tree(rf"{key}\{child}")
        winreg.DeleteKey(winreg.HKEY_CURRENT_USER, key)
    except FileNotFoundError:
        pass


def delete_value(key, name):
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, key, 0, winreg.KEY_SET_VALUE) as handle:
            winreg.DeleteValue(handle, name)
    except FileNotFoundError:
        pass


def installed_products(upgrade_code=UPGRADE_CODE):
    """Product codes Windows Installer has for an upgrade code."""
    msi = ctypes.WinDLL("msi")
    products = []
    while True:
        product = ctypes.create_unicode_buffer(39)
        if msi.MsiEnumRelatedProductsW(upgrade_code, 0, len(products), product) != 0:
            return products
        products.append(product.value)


def package_table(package, name):
    """The rows of one of a package's tables, each a list of strings. Reads
    the file and installs nothing."""
    from ctypes import wintypes

    msi = ctypes.WinDLL("msi")
    handle = wintypes.ULONG
    msi.MsiOpenDatabaseW.argtypes = [wintypes.LPCWSTR, ctypes.c_void_p, ctypes.POINTER(handle)]
    msi.MsiDatabaseOpenViewW.argtypes = [handle, wintypes.LPCWSTR, ctypes.POINTER(handle)]
    msi.MsiViewExecute.argtypes = [handle, handle]
    msi.MsiViewFetch.argtypes = [handle, ctypes.POINTER(handle)]
    msi.MsiRecordGetFieldCount.argtypes = [handle]
    msi.MsiRecordGetStringW.argtypes = [
        handle, wintypes.UINT, wintypes.LPWSTR, ctypes.POINTER(wintypes.DWORD),
    ]
    msi.MsiCloseHandle.argtypes = [handle]

    def check(code):
        if code:
            raise OSError(f"Windows Installer error {code} reading {name} from {package}")

    database, view = handle(), handle()
    check(msi.MsiOpenDatabaseW(str(package), None, ctypes.byref(database)))  # None: read only
    try:
        check(msi.MsiDatabaseOpenViewW(database, f"SELECT * FROM `{name}`", ctypes.byref(view)))
        check(msi.MsiViewExecute(view, 0))
        rows = []
        while True:
            record = handle()
            code = msi.MsiViewFetch(view, ctypes.byref(record))
            if code == 259:  # ERROR_NO_MORE_ITEMS
                return rows
            check(code)
            row = []
            for field in range(1, msi.MsiRecordGetFieldCount(record) + 1):
                text = ctypes.create_unicode_buffer(8192)
                length = wintypes.DWORD(len(text))
                # A binary column has no text.
                failed = msi.MsiRecordGetStringW(record, field, text, ctypes.byref(length))
                row.append("" if failed else text.value)
            rows.append(row)
            msi.MsiCloseHandle(record)
    finally:
        msi.MsiCloseHandle(view)
        msi.MsiCloseHandle(database)


def known_folder(csidl):
    path = ctypes.create_unicode_buffer(260)
    ctypes.windll.shell32.SHGetFolderPathW(None, csidl, None, 0, path)
    return Path(path.value)


@unittest.skipUnless(sys.platform == "win32", "requires Windows")
class ReleaseIdentityTest(unittest.TestCase):
    """The package as it is released. Only read: installing it would touch
    the real installation."""

    @classmethod
    def setUpClass(cls):
        temp = tempfile.TemporaryDirectory(prefix="spotifast-msi-test-")
        cls.addClassCleanup(temp.cleanup)
        root = Path(temp.name).resolve()
        cls.package = root / "release.msi"
        build_msi.build(build_payload(root / "payload", FIRST), cls.package, FIRST, architecture())

    def table(self, name):
        return package_table(self.package, name)

    def test_it_is_the_mods_own_program(self):
        properties = dict(self.table("Property"))
        repository = build_msi.repository()
        self.assertNotIn("crmne", repository)
        self.assertEqual(properties["ProductName"], "Spotifast Local Files")
        self.assertEqual(properties["Manufacturer"], "perscribe")
        self.assertIn("© 2026 Carmine Paolino", properties["ARPCOMMENTS"])
        self.assertEqual(properties["ARPURLINFOABOUT"], repository)
        self.assertEqual(properties["ARPHELPLINK"], f"{repository}/issues")
        self.assertEqual(properties["ARPURLUPDATEINFO"], f"{repository}/releases")
        # Only earlier versions of the mod are replaced.
        self.assertEqual({row[0] for row in self.table("Upgrade")}, {properties["UpgradeCode"]})
        names = {row[2].split("|")[-1] for row in self.table("Shortcut")}
        self.assertEqual(names, {"Spotifast Local Files"})
        folders = {row[0]: row[2].split("|")[-1] for row in self.table("Directory")}
        self.assertEqual(folders["INSTALLFOLDER"], "Spotifast-local-files")

    def test_it_never_looks_at_an_upstream_install(self):
        tables = [row[0] for row in self.table("_Tables")]
        for table in tables:
            for row in self.table(table):
                for text in row:
                    for code in UPSTREAM:
                        self.assertNotIn(code, text.upper(), table)
                    self.assertNotIn("unins000", text.lower(), table)
                    self.assertNotIn("inno setup", text.lower(), table)
        # What it writes, looks up and removes is under its own names, but for
        # the link scheme and what Windows itself keeps. Of upstream's it only
        # reads the folder, to keep out of it.
        own = (
            "software\\spotifast-local-files\\",
            "software\\classes\\spotifast-local-files.spotify",
        )
        shared = ("software\\classes\\spotify", "software\\registeredapplications")
        written = [row[2].lower() for row in self.table("Registry")]
        looked_up = [row[2].lower() for row in self.table("RegLocator") if row[1] == "1"]  # HKCU
        self.assertTrue(written and looked_up)
        looked_up.remove("software\\spotifast\\installer")
        looked_up.remove(
            "software\\microsoft\\windows\\shell\\associations\\urlassociations\\spotify\\userchoice"
        )
        for key in written + looked_up:
            self.assertTrue(key.startswith(own) or key.startswith(shared), key)
        registered = [row[3] for row in self.table("Registry") if row[2].lower() == shared[1]]
        self.assertEqual(registered, ["Spotifast-local-files"])
        # Nothing but the folder, once empty (no file name).
        self.assertEqual([row[2] for row in self.table("RemoveFile")], [""])


@unittest.skipUnless(sys.platform == "win32", "requires Windows")
class PackageTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temp = tempfile.TemporaryDirectory(prefix="spotifast-msi-test-")
        cls.addClassCleanup(cls.temp.cleanup)
        # The long form: a runner's TEMP is an 8.3 path.
        cls.root = Path(cls.temp.name).resolve()
        cls.payloads = {}
        cls.packages = {}
        for version in (FIRST, SECOND):
            cls.payloads[version] = build_payload(cls.root / f"payload-{version}", version)
            cls.packages[version] = cls.root / f"{IDENTITY}-{version}.msi"
            build_msi.build(cls.payloads[version], cls.packages[version], version, architecture(), DEFINES)
        cls.other = cls.root / f"{OTHER}.msi"
        build_msi.build(
            cls.payloads[FIRST], cls.other, FIRST, architecture(),
            identity(OTHER, f"{OTHER} Display", OTHER_UPGRADE_CODE, f"{OTHER}None"),
        )
        programs = Path(os.environ["APPDATA"], "Microsoft", "Windows", "Start Menu", "Programs")
        cls.start_menu = programs / f"{DISPLAY_NAME}.lnk"
        cls.other_start_menu = programs / f"{OTHER} Display.lnk"
        cls.desktop = known_folder(0x10) / f"{DISPLAY_NAME}.lnk"  # CSIDL_DESKTOPDIRECTORY
        cls.default_folder = Path(os.environ["LOCALAPPDATA"], "Programs", IDENTITY)

    def setUp(self):
        # A space, as in most real profile paths, exercises the quoting.
        self.folder = self.root / uuid.uuid4().hex / "Spotifast Test"
        self.processes = []
        self.logs = []
        self.addCleanup(self.clean_up)

    def clean_up(self):
        for process in self.processes:
            if process.poll() is None:
                process.terminate()
            process.wait(timeout=10)
        for product in installed_products() + installed_products(OTHER_UPGRADE_CODE):
            self.msiexec("/x", product)
        delete_tree(rf"Software\Classes\{SCHEME}")
        delete_tree(LINK_CHOICE)
        for name in (IDENTITY, OTHER):
            delete_tree(rf"Software\Classes\{name}.spotify")
            delete_tree(rf"Software\{name}")
            delete_value(r"Software\RegisteredApplications", name)
        for shortcut in (self.start_menu, self.other_start_menu, self.desktop):
            shortcut.unlink(missing_ok=True)

    def msiexec(self, action, target, **properties):
        """Runs msiexec silently and returns its exit code. The command line
        is the one fastframe-update's helper writes: each value in quotes
        after its name, as msiexec reads them."""
        log = self.root / f"{uuid.uuid4().hex}.log"
        self.logs.append(log)
        msiexec = Path(os.environ["SystemRoot"], "System32", "msiexec.exe")
        command = f'"{msiexec}" {action} "{target}" /qn /norestart /l*v "{log}"'
        command += "".join(f' {name}="{value}"' for name, value in properties.items())
        for _ in range(30):
            code = subprocess.run(command, timeout=600).returncode
            if code != 1618:  # Another installation is still finishing.
                return code
            time.sleep(2)
        return code

    def assertSucceeded(self, code):
        if code != 0:
            self.fail(f"msiexec returned {code}\n" + read_log(self.logs[-1])[-20000:])

    def install(self, version, **properties):
        return self.msiexec("/i", self.packages[version], **properties)

    def install_like_the_updater(self, version):
        return self.install(version, INSTALLFOLDER=self.folder)

    def uninstall(self, version):
        return self.msiexec("/x", self.packages[version])

    def start(self, executable):
        ready = self.root / f"{uuid.uuid4().hex}.ready"
        process = subprocess.Popen(
            [str(executable), str(ready)], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            creationflags=subprocess.CREATE_NO_WINDOW,
        )
        self.processes.append(process)
        deadline = time.monotonic() + 10
        while not ready.exists() and time.monotonic() < deadline:
            self.assertIsNone(process.poll())
            time.sleep(0.01)
        self.assertTrue(ready.exists())
        return process

    def portable_copy(self):
        folder = self.root / uuid.uuid4().hex / "portable"
        folder.mkdir(parents=True)
        return Path(shutil.copy2(self.payloads[FIRST] / "spotifast.exe", folder))

    def contents(self):
        return {path.name: path.read_bytes() for path in self.folder.iterdir() if path.is_file()}

    def assertInstalled(self, version, links=None):
        """VERSION is installed, with the links unless LINKS is the command
        of another program that has them."""
        self.assertEqual({path.name for path in self.folder.iterdir() if path.is_file()}, FILES)
        self.assertEqual(
            (self.folder / "spotifast.exe").read_bytes(),
            (self.payloads[version] / "spotifast.exe").read_bytes(),
        )
        self.assertEqual((self.folder / "spotifast-installer.txt").read_text().strip(), "spotifast-installer-v1")
        self.assertEqual(len(installed_products()), 1)
        self.assertEqual(value(INSTALLER, "InstallFolder"), f"{self.folder}\\")
        command = f'"{self.folder}\\spotifast.exe" "%1"'
        self.assertEqual(value(LINK_COMMAND), links or command)
        self.assertEqual(value(OWN_LINK_COMMAND), command)
        self.assertEqual(value(rf"Software\{IDENTITY}\Capabilities\URLAssociations", SCHEME), f"{IDENTITY}.spotify")
        self.assertEqual(value(r"Software\RegisteredApplications", IDENTITY), rf"Software\{IDENTITY}\Capabilities")
        self.assertTrue(self.start_menu.exists())
        self.assertEqual(value(rf"Software\{IDENTITY}\Capabilities", "ApplicationName"), DISPLAY_NAME)
        self.assertFalse(self.default_folder.exists())

    def stage_update(self, name="0123456789abcdef", prefix=".spotifast-local-files-update-"):
        """A staging folder as fastframe-update leaves one: its helper and
        the previous version, some of it nested and read-only."""
        staging = self.folder / f"{prefix}{name}"
        (staging / "previous").mkdir(parents=True)
        (staging / "helper.exe").write_bytes(b"helper")
        (staging / "result.txt").write_text("Updated to 1.0.0")
        backup = staging / "previous" / "spotifast.exe"
        backup.write_bytes(b"previous")
        os.chmod(backup, 0o444)
        return staging

    def hold(self, path):
        """Keeps PATH open, as a running helper keeps its own file: Windows
        refuses to delete it meanwhile."""
        handle = open(path, "rb")
        self.addCleanup(handle.close)
        return handle

    def assertFolderGone(self):
        if self.folder.exists():
            left = sorted(str(path.relative_to(self.folder)) for path in self.folder.rglob("*"))
            self.fail(f"{self.folder} still holds {left}\n" + read_log(self.logs[-1])[-20000:])

    def assertRemoved(self, links=None):
        self.assertFalse(self.folder.exists() and any(p.name in FILES for p in self.folder.iterdir()))
        self.assertEqual(installed_products(), [])
        self.assertEqual(value(LINK_COMMAND), links)
        self.assertEqual(key_exists(rf"Software\Classes\{SCHEME}"), links is not None)
        for key in (rf"Software\Classes\{IDENTITY}.spotify", rf"Software\{IDENTITY}"):
            self.assertFalse(key_exists(key), key)
        self.assertIsNone(value(r"Software\RegisteredApplications", IDENTITY))
        self.assertFalse(self.start_menu.exists())
        self.assertFalse(self.desktop.exists())

    def test_installs_where_the_updater_says_and_uninstalls_cleanly(self):
        self.assertSucceeded(self.install_like_the_updater(FIRST))
        self.assertInstalled(FIRST)
        self.assertFalse(self.desktop.exists())
        self.assertSucceeded(self.uninstall(FIRST))
        self.assertRemoved()
        self.assertFolderGone()

    def test_uninstall_removes_what_the_updater_staged(self):
        self.assertSucceeded(self.install_like_the_updater(FIRST))
        self.stage_update()
        self.stage_update("abc")
        self.assertSucceeded(self.uninstall(FIRST))
        self.assertRemoved()
        self.assertFolderGone()

    def test_uninstall_removes_only_staging_folders_and_goes_on_past_a_held_file(self):
        self.assertSucceeded(self.install_like_the_updater(FIRST))
        held = self.stage_update()
        cleared = self.stage_update("abc")
        handle = self.hold(held / "helper.exe")
        mine = self.folder / "notes"
        mine.mkdir()
        (mine / "keep.txt").write_text("not Spotifast's")
        (self.folder / ".spotifast-local-files-update-file").write_text("not a folder")
        (self.folder / ".spotifast-local-files-updater").mkdir()
        self.assertSucceeded(self.uninstall(FIRST))
        self.assertRemoved()
        self.assertFalse(cleared.exists())
        self.assertEqual({path.name for path in held.rglob("*")}, {"helper.exe"})
        self.assertEqual((mine / "keep.txt").read_text(), "not Spotifast's")
        self.assertTrue((self.folder / ".spotifast-local-files-update-file").is_file())
        self.assertTrue((self.folder / ".spotifast-local-files-updater").is_dir())
        handle.close()

    def test_uninstall_removes_what_the_mod_staged_under_upstreams_name(self):
        # Before 1.0.0 the mod used upstream's name. Only the mod's own folder
        # name tells that it was the mod.
        self.folder = self.folder.parent / "Spotifast-local-files"
        self.assertSucceeded(self.install_like_the_updater(FIRST))
        self.stage_update()
        self.stage_update(prefix=".spotifast-update-")
        self.assertSucceeded(self.uninstall(FIRST))
        self.assertRemoved()
        self.assertFolderGone()

    def test_uninstall_leaves_what_another_spotifast_may_have_staged(self):
        self.assertSucceeded(self.install_like_the_updater(FIRST))
        mine = self.stage_update()
        theirs = self.stage_update(prefix=".spotifast-update-")
        self.assertSucceeded(self.uninstall(FIRST))
        self.assertRemoved()
        self.assertFalse(mine.exists())
        self.assertTrue((theirs / "previous" / "spotifast.exe").exists())
        self.assertIn(f"may be another Spotifast's: {theirs}", read_log(self.logs[-1]))
        os.chmod(theirs / "previous" / "spotifast.exe", 0o644)  # So the cleanup can.

    def test_update_keeps_what_the_updater_staged(self):
        # The old version is uninstalled inside the update, while the
        # updater's helper runs it from its staging folder.
        self.assertSucceeded(self.install_like_the_updater(FIRST))
        staging = self.stage_update()
        before = {path.relative_to(staging): path.read_bytes() for path in staging.rglob("*") if path.is_file()}
        handle = self.hold(staging / "helper.exe")
        self.assertSucceeded(self.install_like_the_updater(SECOND))
        self.assertInstalled(SECOND)
        self.assertEqual(
            {path.relative_to(staging): path.read_bytes() for path in staging.rglob("*") if path.is_file()},
            before,
        )
        handle.close()
        self.assertSucceeded(self.uninstall(SECOND))
        self.assertRemoved()
        self.assertFolderGone()

    def test_uninstall_leaves_links_another_program_took_over(self):
        self.assertSucceeded(self.install_like_the_updater(FIRST))
        other = r'"C:\Other\Spotify.exe" --protocol-uri="%1"'
        set_value(LINK_COMMAND, "", other)
        self.assertSucceeded(self.uninstall(FIRST))
        self.assertEqual(value(LINK_COMMAND), other)
        self.assertFalse(key_exists(rf"Software\Classes\{IDENTITY}.spotify"))

    def test_links_another_program_has_stay_with_it(self):
        # The official client, installed before.
        official = r'"C:\Other\Spotify.exe" --protocol-uri="%1"'
        set_value(LINK_COMMAND, "", official)
        self.assertSucceeded(self.install_like_the_updater(FIRST))
        self.assertInstalled(FIRST, links=official)
        self.assertSucceeded(self.install_like_the_updater(SECOND))
        self.assertInstalled(SECOND, links=official)
        self.assertSucceeded(self.uninstall(SECOND))
        self.assertRemoved(links=official)

    def test_an_update_does_not_take_back_links_another_program_took_over(self):
        self.assertSucceeded(self.install_like_the_updater(FIRST))
        self.assertInstalled(FIRST)
        official = r'"C:\Other\Spotify.exe" --protocol-uri="%1"'
        set_value(LINK_COMMAND, "", official)
        self.assertSucceeded(self.install_like_the_updater(SECOND))
        self.assertInstalled(SECOND, links=official)
        self.assertSucceeded(self.uninstall(SECOND))
        self.assertRemoved(links=official)
        # Once that program is gone nobody has them, for an update as well.
        delete_tree(rf"Software\Classes\{SCHEME}")
        self.assertSucceeded(self.install_like_the_updater(FIRST))
        self.assertInstalled(FIRST)
        delete_tree(rf"Software\Classes\{SCHEME}")
        self.assertSucceeded(self.install_like_the_updater(SECOND))
        self.assertInstalled(SECOND)

    def test_links_chosen_in_windows_settings_are_not_claimed(self):
        # All that shows for an app from the Store.
        set_value(rf"{LINK_CHOICE}\UserChoice", "ProgId", "AppXother")
        self.assertSucceeded(self.install_like_the_updater(FIRST))
        self.assertIsNone(value(LINK_COMMAND))
        self.assertEqual(value(r"Software\RegisteredApplications", IDENTITY), rf"Software\{IDENTITY}\Capabilities")

    def test_it_refuses_the_folder_of_the_original(self):
        folder = self.install_other()
        before = {path.name: path.read_bytes() for path in folder.iterdir()}
        self.folder = folder
        self.assertNotEqual(self.install_like_the_updater(FIRST), 0)
        self.assertIn(f"The original Spotifast is installed in {folder}", read_log(self.logs[-1]))
        self.assertEqual({path.name: path.read_bytes() for path in folder.iterdir()}, before)
        self.assertEqual(installed_products(), [])
        self.assertOtherInstalled(folder)
        # Spelled another way it is the same folder.
        self.folder = Path(str(folder).upper())
        self.assertNotEqual(self.install_like_the_updater(FIRST), 0)
        self.assertEqual(installed_products(), [])

    def test_running_copy_stops_a_silent_uninstall_before_anything_goes(self):
        self.assertSucceeded(self.install_like_the_updater(FIRST))
        process = self.start(self.folder / "spotifast.exe")
        before = self.contents()
        self.assertNotEqual(self.uninstall(FIRST), 0)
        self.assertEqual(self.contents(), before)
        self.assertEqual(len(installed_products()), 1)
        self.assertTrue(self.start_menu.exists())
        self.assertIsNone(process.poll())

    def test_portable_copy_does_not_block_uninstall(self):
        self.assertSucceeded(self.install_like_the_updater(FIRST))
        portable = self.start(self.portable_copy())
        self.assertSucceeded(self.uninstall(FIRST))
        self.assertRemoved()
        self.assertIsNone(portable.poll())

    def test_missing_executable_does_not_block_uninstall(self):
        self.assertSucceeded(self.install_like_the_updater(FIRST))
        (self.folder / "spotifast.exe").unlink()
        self.assertSucceeded(self.uninstall(FIRST))
        self.assertRemoved()

    def test_update_closes_only_the_installed_copy_and_keeps_choices(self):
        self.assertSucceeded(self.install(FIRST, INSTALLFOLDER=self.folder, DESKTOPSHORTCUT=1))
        self.assertTrue(self.desktop.exists())
        installed = self.start(self.folder / "spotifast.exe")
        portable = self.start(self.portable_copy())
        self.assertSucceeded(self.install_like_the_updater(SECOND))
        installed.wait(timeout=10)
        self.assertIsNone(portable.poll())
        self.assertInstalled(SECOND)
        self.assertTrue(self.desktop.exists())

    def test_package_run_by_hand_updates_the_folder_in_use(self):
        self.assertSucceeded(self.install(FIRST, INSTALLFOLDER=self.folder))
        self.assertSucceeded(self.install(SECOND))
        self.assertInstalled(SECOND)

    def test_older_package_does_not_replace_a_newer_one(self):
        self.assertSucceeded(self.install_like_the_updater(SECOND))
        self.assertNotEqual(self.install_like_the_updater(FIRST), 0)
        self.assertInstalled(SECOND)

    def drill_package(self, version, broken=False):
        """A package of VERSION whose program updates itself."""
        payload = self.root / f"drill-{uuid.uuid4().hex}"
        shutil.copytree(self.payloads[version], payload)
        program = payload / "spotifast.exe"
        subprocess.run(
            [DRILL, "write", program, version, IDENTITY, "broken" if broken else "fine"],
            check=True, timeout=60,
        )
        package = payload.with_suffix(".msi")
        build_msi.build(payload, package, version, architecture(), DEFINES)
        return package, program.read_bytes()

    def update_itself(self, new, expected):
        """Installs a first version, lets it update itself with NEW, and
        returns the program from before."""
        old, program = self.drill_package(FIRST)
        self.assertSucceeded(self.msiexec("/i", old, INSTALLFOLDER=self.folder))
        self.assertEqual((self.folder / "spotifast.exe").read_bytes(), program)
        subprocess.run(
            [DRILL, "installed", self.folder / "spotifast.exe", new, expected], check=True, timeout=600,
        )
        self.assertEqual({path.name for path in self.folder.iterdir() if path.is_file()}, FILES)
        self.assertEqual(len(installed_products()), 1)
        self.assertEqual(value(INSTALLER, "InstallFolder"), f"{self.folder}\\")
        return program

    def installed_version(self):
        """The version Windows lists under installed apps."""
        text = ctypes.create_unicode_buffer(64)
        length = ctypes.c_ulong(len(text))
        product = installed_products()[0]
        ctypes.WinDLL("msi").MsiGetProductInfoW(product, "VersionString", text, ctypes.byref(length))
        return text.value

    @unittest.skipUnless(DRILL, "requires UPDATE_DRILL")
    def test_an_installed_copy_updates_itself(self):
        new, program = self.drill_package(SECOND)
        self.update_itself(new, "updated")
        self.assertEqual((self.folder / "spotifast.exe").read_bytes(), program)
        self.assertEqual(self.installed_version(), SECOND)
        self.assertEqual(value(LINK_COMMAND), f'"{self.folder}\\spotifast.exe" "%1"')
        self.assertTrue(self.start_menu.exists())
        self.assertSucceeded(self.msiexec("/x", installed_products()[0]))
        self.assertRemoved()
        self.assertFolderGone()

    @unittest.skipUnless(DRILL, "requires UPDATE_DRILL")
    def test_an_update_that_cannot_be_installed_leaves_the_old_version(self):
        new = self.root / "broken.msi"
        new.write_bytes(b"not a package")
        program = self.update_itself(new, "restored")
        self.assertEqual((self.folder / "spotifast.exe").read_bytes(), program)
        self.assertEqual(self.installed_version(), FIRST)

    @unittest.skipUnless(DRILL, "requires UPDATE_DRILL")
    def test_an_update_that_does_not_start_brings_the_old_version_back(self):
        new, _ = self.drill_package(SECOND, broken=True)
        program = self.update_itself(new, "restored")
        self.assertEqual((self.folder / "spotifast.exe").read_bytes(), program)
        # Windows still lists the new version. A fixed one installs over it.
        self.assertEqual(self.installed_version(), SECOND)
        fixed, program = self.drill_package(SECOND)
        self.assertSucceeded(self.msiexec("/i", fixed, INSTALLFOLDER=self.folder))
        self.assertEqual((self.folder / "spotifast.exe").read_bytes(), program)
        self.assertEqual(self.installed_version(), SECOND)

    def install_other(self):
        """The other program in its own folder, and what there is of it."""
        folder = self.folder.parent / "Other Spotifast"
        self.assertSucceeded(self.msiexec("/i", self.other, INSTALLFOLDER=folder))
        return folder

    def assertOtherInstalled(self, folder):
        self.assertEqual({path.name for path in folder.iterdir()}, FILES)
        self.assertEqual(len(installed_products(OTHER_UPGRADE_CODE)), 1)
        self.assertEqual(value(rf"Software\{OTHER}\Installer", "InstallFolder"), f"{folder}\\")
        self.assertEqual(
            value(rf"Software\Classes\{OTHER}.spotify\shell\open\command"), f'"{folder}\\spotifast.exe" "%1"',
        )
        self.assertEqual(value(r"Software\RegisteredApplications", OTHER), rf"Software\{OTHER}\Capabilities")
        self.assertTrue(self.other_start_menu.exists())

    def test_another_spotifast_installed_first_is_left_alone(self):
        # Upstream's, then the mod, updated and removed beside it, with
        # upstream's running. The links stay upstream's throughout.
        folder = self.install_other()
        theirs = f'"{folder}\\spotifast.exe" "%1"'
        running = self.start(folder / "spotifast.exe")
        self.assertSucceeded(self.install_like_the_updater(FIRST))
        self.assertInstalled(FIRST, links=theirs)
        self.assertOtherInstalled(folder)
        self.assertSucceeded(self.install_like_the_updater(SECOND))
        self.assertInstalled(SECOND, links=theirs)
        self.assertOtherInstalled(folder)
        self.assertSucceeded(self.uninstall(SECOND))
        self.assertRemoved(links=theirs)
        self.assertOtherInstalled(folder)
        self.assertIsNone(running.poll())

    def test_another_spotifast_installed_later_comes_and_goes(self):
        self.assertSucceeded(self.install_like_the_updater(FIRST))
        folder = self.install_other()
        self.assertInstalled(FIRST)
        # The original's own package takes the links whoever has them.
        theirs = f'"{folder}\\spotifast.exe" "%1"'
        set_value(LINK_COMMAND, "", theirs)
        # Removing the mod leaves the links with the one that has them.
        self.assertSucceeded(self.uninstall(FIRST))
        self.assertRemoved(links=theirs)
        self.assertOtherInstalled(folder)
        # And the other way round.
        self.assertSucceeded(self.install_like_the_updater(FIRST))
        self.assertInstalled(FIRST, links=theirs)
        self.assertSucceeded(self.msiexec("/x", self.other))
        self.assertIsNone(value(LINK_COMMAND))
        self.assertFalse(folder.exists())
        self.assertSucceeded(self.install_like_the_updater(SECOND))
        self.assertInstalled(SECOND)


if __name__ == "__main__":
    unittest.main()
