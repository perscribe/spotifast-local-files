"""Takes the README screenshots and the social preview again.

    python contrib/perscribe/readme/capture.py

Builds examples/readme_shots.rs, which draws the real interface offline around
invented songs and playlists, and runs it once per picture. covers.py draws the
cover art and writes the local songs. Nothing signs in, and no account,
playlist or real album art is read. Each run opens on a separate Windows
desktop that is never shown, so no window appears and the keyboard focus stays
where it is.

Needs Windows, the build tools in CONTRIBUTING.md, Python with Pillow, ffmpeg
on PATH, and Microsoft Edge for the social preview.

    --exe PATH      use a built readme_shots.exe instead of building it
    --only NAME     take one picture (the names in SHOTS, or `social`)
"""

import argparse
import ctypes
import os
import subprocess
import tempfile
from ctypes import wintypes
from pathlib import Path

from PIL import Image, ImageDraw

import covers

ROOT = Path(__file__).resolve().parents[3]
OUT = ROOT / ".github" / "assets"
DESKTOP = "spotifast-readme-captures"
ZOOM = 1.5  # sharper than 1 on high-density screens, and still small files

# name: page, extras, window size, what to crop, and the pointer's part: "X,Y"
# clicks there, "X,Y:X,Y" holds a drag between the two, "-" does nothing. All
# in points. After an interface change, look at the pictures with --raw.
SHOTS = {
    "app": ("playlist:pl0", "queue", (1240, 780), None, "-"),
    "local-files": ("local-files", "", (1200, 960), None, "-"),
    "add": ("local-files", "", (1200, 800), (0, 239, 860, 700), "340,628:140,547"),
    "save-in": ("playlist:pl0", "", (1200, 800), (0, 200, 860, 800), "208,756"),
}


class StartupInfo(ctypes.Structure):
    _fields_ = [
        ("cb", wintypes.DWORD),
        ("lpReserved", wintypes.LPWSTR),
        ("lpDesktop", wintypes.LPWSTR),
        ("lpTitle", wintypes.LPWSTR),
        *[(name, wintypes.DWORD) for name in ("dwX", "dwY", "dwXSize", "dwYSize")],
        *[(name, wintypes.DWORD) for name in ("dwXCountChars", "dwYCountChars", "dwFillAttribute", "dwFlags")],
        ("wShowWindow", wintypes.WORD),
        ("cbReserved2", wintypes.WORD),
        ("lpReserved2", ctypes.c_void_p),
        *[(name, wintypes.HANDLE) for name in ("hStdInput", "hStdOutput", "hStdError")],
    ]


class ProcessInformation(ctypes.Structure):
    _fields_ = [
        ("hProcess", wintypes.HANDLE),
        ("hThread", wintypes.HANDLE),
        ("dwProcessId", wintypes.DWORD),
        ("dwThreadId", wintypes.DWORD),
    ]


def run_unseen(command, seconds=90):
    """Runs `command` on a desktop nobody sees and waits for it to finish."""
    user32 = ctypes.WinDLL("user32", use_last_error=True)
    kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
    user32.CreateDesktopW.restype = wintypes.HANDLE
    user32.CloseDesktop.argtypes = [wintypes.HANDLE]
    kernel32.WaitForSingleObject.argtypes = [wintypes.HANDLE, wintypes.DWORD]
    kernel32.TerminateProcess.argtypes = [wintypes.HANDLE, wintypes.UINT]
    kernel32.CloseHandle.argtypes = [wintypes.HANDLE]
    all_access = 0x01FF
    desktop = user32.CreateDesktopW(DESKTOP, None, None, 0, all_access, None)
    if not desktop:
        raise ctypes.WinError(ctypes.get_last_error())
    startup = StartupInfo(cb=ctypes.sizeof(StartupInfo), lpDesktop=DESKTOP)
    process = ProcessInformation()
    below_normal_no_console = 0x4000 | 0x08000000
    line = ctypes.create_unicode_buffer(subprocess.list2cmdline([str(part) for part in command]))
    try:
        if not kernel32.CreateProcessW(
            None, line, None, None, False, below_normal_no_console, None, None,
            ctypes.byref(startup), ctypes.byref(process),
        ):  # fmt: skip
            raise ctypes.WinError(ctypes.get_last_error())
        if kernel32.WaitForSingleObject(process.hProcess, seconds * 1000):
            kernel32.TerminateProcess(process.hProcess, 1)
            raise SystemExit(f"{command[0]} did not finish in {seconds} seconds")
        kernel32.CloseHandle(process.hThread)
        kernel32.CloseHandle(process.hProcess)
    finally:
        user32.CloseDesktop(desktop)


def build():
    subprocess.run(["cargo", "build", "--locked", "--features", "demo", "--example", "readme_shots"], cwd=ROOT, check=True)
    return ROOT / "target" / "debug" / "examples" / "readme_shots.exe"


def fill_profile(folder):
    """Fills a throwaway profile with the covers and songs of the pictures."""
    covers.write_songs(folder / "Music")
    covers.fill_art_cache(folder / "cache" / "art")


def framed(image):
    """Rounds the window's corners and draws a hairline around it."""
    image = image.convert("RGB")
    over, radius = 4, int(10 * ZOOM)
    size = (image.width * over, image.height * over)
    box = (0, 0, size[0] - 1, size[1] - 1)
    mask = Image.new("L", size, 0)
    ImageDraw.Draw(mask).rounded_rectangle(box, radius * over, fill=255)
    edge = Image.new("L", size, 0)
    ImageDraw.Draw(edge).rounded_rectangle(box, radius * over, outline=110, width=over * 2)
    image = Image.composite(Image.new("RGB", image.size, "#80868f"), image, edge.resize(image.size, Image.LANCZOS))
    image.putalpha(mask.resize(image.size, Image.LANCZOS))
    return image


def shoot(exe, base, name, theme, wait, raw=None):
    page, extras, size, crop, pointer = SHOTS[name]
    shot = base / f"{name}-{theme}.png"
    run_unseen([exe, base, shot, page, theme, extras, *size, ZOOM, wait, pointer])
    image = Image.open(shot)
    if raw:
        image.save(raw / shot.name)
    if crop:
        image = image.crop([round(edge * ZOOM) for edge in crop])
    framed(image).save(OUT / f"{name}-{theme}.webp", quality=88, method=6, exact=False)
    print(f"{name}-{theme}.webp", image.size)


SOCIAL = """<!doctype html><meta charset="utf-8"><style>
* {{ margin: 0; box-sizing: border-box }}
body {{ width: 1280px; height: 640px; overflow: hidden; position: relative; background: #1c1512;
       color: #fff6ec; font-family: "Segoe UI Variable Display", "Segoe UI", sans-serif }}
.text {{ position: absolute; left: 80px; top: 0; height: 640px; width: 470px;
        display: flex; flex-direction: column; justify-content: center }}
.text img {{ width: 92px; margin: 0 0 30px -8px }}
h1 {{ font-size: 62px; line-height: 1.04; font-weight: 650; letter-spacing: -1.5px }}
p {{ font-size: 27px; line-height: 1.35; margin-top: 24px; color: #d8c8bb }}
small {{ font-size: 18px; margin-top: 34px; color: #a08f83 }}
.shot {{ position: absolute; left: 610px; top: 84px; width: 1120px }}
</style><div class="text"><img src="{logo}"><h1>Spotifast<br>Local Files</h1>
<p>A Spotify app for Windows that also plays the music on your PC.</p>
<small>Unofficial modified version of Spotifast</small></div><img class="shot" src="{shot}">"""


def social(base):
    """Draws the 1280x640 picture GitHub shows when the repository is linked."""
    page = base / "social.html"
    logo, shot = (OUT / name for name in ("logo.svg", "app-dark.webp"))
    page.write_text(SOCIAL.format(logo=logo.as_uri(), shot=shot.as_uri()), encoding="utf-8")
    edge = Path(os.environ["ProgramFiles(x86)"]) / "Microsoft" / "Edge" / "Application" / "msedge.exe"
    target = base / "social.png"
    command = [edge, "--headless=new", f"--user-data-dir={base / 'edge'}", "--hide-scrollbars"]
    command += ["--force-device-scale-factor=1", "--window-size=1400,900", "--virtual-time-budget=4000"]
    subprocess.run([*command, f"--screenshot={target}", page.as_uri()], check=True, capture_output=True)
    image = Image.open(target).convert("RGB").crop((0, 0, 1280, 640))
    image.save(OUT / "social-preview.png", optimize=True)
    print("social-preview.png", image.size)


def main():
    parser = argparse.ArgumentParser(description="Takes the README pictures again.")
    parser.add_argument("--exe", type=Path, help="a built readme_shots.exe, instead of building it")
    parser.add_argument("--only", choices=[*SHOTS, "social"], help="take one picture")
    parser.add_argument("--wait", type=int, default=8000, help="milliseconds before each picture, for a busy PC")
    parser.add_argument("--raw", type=Path, help="also keep the uncropped captures in this folder")
    options = parser.parse_args()
    OUT.mkdir(parents=True, exist_ok=True)
    # Edge and the app may still hold a file for a moment after they end.
    with tempfile.TemporaryDirectory(prefix="spotifast-readme-", ignore_cleanup_errors=True) as folder:
        base = Path(folder)
        if options.only != "social":
            exe = (options.exe or build()).resolve()
            fill_profile(base)
            for name in [options.only] if options.only else SHOTS:
                for theme in ("dark", "light"):
                    shoot(exe, base, name, theme, options.wait, options.raw)
        if options.only in (None, "social"):
            social(base)


if __name__ == "__main__":
    main()
