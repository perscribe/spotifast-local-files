"""Draws the made-up cover art and local songs the README screenshots show.

Every picture is drawn here from a seed, so the screenshots hold no real
album art, need no network, and come out the same each time.
"""

import functools
import hashlib
import io
import random
import subprocess
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

SIZE = 640
OVER = 2  # drawn at twice the size, then scaled down, for smooth edges

PALETTES = [
    ("#1b1f3b", "#f2545b", "#f5dfbb", "#0e9594"),
    ("#f6e7cb", "#d9472b", "#23395b", "#e9b44c"),
    ("#0b3954", "#bfd7ea", "#ff6663", "#e0ff4f"),
    ("#2d1e2f", "#f7b32b", "#e3655b", "#fcf6b1"),
    ("#e8e4dc", "#2f4858", "#86bbd8", "#f26419"),
    ("#14213d", "#fca311", "#e5e5e5", "#5c7aea"),
    ("#3d2645", "#832161", "#f0b7b3", "#f0eff4"),
    ("#283d3b", "#c44536", "#edddd4", "#d9a441"),
    ("#f4f1de", "#e07a5f", "#3d405b", "#f2cc8f"),
    ("#22223b", "#9a8c98", "#f2e9e4", "#c9ada7"),
]

# The invented songs in the Local files folder: title, artist, album, seconds.
SONGS = [
    ("Attic Window", "Paper Harbour", "Tape Room", 214),
    ("Blue Kettle", "Paper Harbour", "Tape Room", 187),
    ("Coastal Bus", "Nora Vale", "Off Season", 243),
    ("Dust on the Dial", "The Low Lanterns", "Live at the Boathouse", 305),
    ("Every Other Sunday", "Nora Vale", "Off Season", 198),
    ("Ferry Lights", "The Low Lanterns", "Live at the Boathouse", 276),
    ("Garden Demo", "Paper Harbour", "Tape Room", 132),
    ("Half a Mile Out", "Nora Vale", "Off Season", 229),
    ("Ink and Salt", "Marlow Pines", "Rehearsals", 251),
    ("Last Tram", "Marlow Pines", "Rehearsals", 203),
    ("Night Shift", "The Low Lanterns", "Live at the Boathouse", 342),
    ("Spare Key", "Marlow Pines", "Rehearsals", 176),
]


# The covers examples/readme_shots.rs uses: albums, playlists, and a person.
COVERS = [*range(6), *range(20, 29), 40]


def _sun(draw, rng, colours, size):
    _, b, c, d = colours
    r = int(size * rng.uniform(0.2, 0.3))
    x, y = int(size * rng.uniform(0.35, 0.65)), int(size * 0.42)
    draw.ellipse((x - r, y - r, x + r, y + r), fill=b)
    top = int(size * 0.58)
    for index, colour in enumerate((c, d, b)):
        edge = top + index * size // 7
        draw.polygon(
            [(0, edge), (size * rng.uniform(0.3, 0.7), edge - size * 0.09), (size, edge), (size, size), (0, size)],
            fill=colour,
        )


def _arcs(draw, rng, colours, size):
    x, y = rng.choice([(0, size), (size, size), (0, 0), (size, 0)])
    for step in range(9, 0, -1):
        r = size * step / 8
        draw.ellipse((x - r, y - r, x + r, y + r), fill=colours[step % 4])


def _stripes(draw, rng, colours, size):
    at = 0
    while at < size:
        width = int(size * rng.uniform(0.03, 0.14))
        draw.polygon(
            [(at, 0), (at + width, 0), (at + width - size // 4, size), (at - size // 4, size)],
            fill=rng.choice(colours[1:]),
        )
        at += width + int(size * rng.uniform(0.02, 0.09))


def _tiles(draw, rng, colours, size):
    count = rng.choice([3, 4])
    cell = size // count + 1
    for row in range(count):
        for column in range(count):
            x, y = column * cell, row * cell
            draw.rectangle((x, y, x + cell, y + cell), fill=rng.choice(colours))
            box = rng.choice([(x, y), (x - cell, y), (x, y - cell), (x - cell, y - cell)])
            draw.pieslice((*box, box[0] + 2 * cell, box[1] + 2 * cell), *_quarter(box, x, y), fill=rng.choice(colours))


def _quarter(box, x, y):
    start = {(True, True): 180, (False, True): 270, (False, False): 0, (True, False): 90}
    angle = start[(box[0] == x, box[1] == y)]
    return angle, angle + 90


def _circles(draw, rng, colours, size):
    for colour in (colours[1], colours[2], colours[3]):
        r = size * rng.uniform(0.18, 0.34)
        x, y = size * rng.uniform(0.25, 0.75), size * rng.uniform(0.25, 0.75)
        draw.ellipse((x - r, y - r, x + r, y + r), fill=colour)


def _bars(draw, rng, colours, size):
    count = 9
    gap = size / (count * 2 + 1)
    for index in range(count):
        height = size * rng.uniform(0.15, 0.7)
        x = gap * (index * 2 + 1)
        draw.rounded_rectangle(
            (x, size / 2 - height / 2, x + gap, size / 2 + height / 2), gap / 2, fill=colours[1 + index % 3]
        )


def cover(seed, size=SIZE):
    """The cover for `seed`, always the same one."""
    rng = random.Random(f"cover-{seed}")
    colours = PALETTES[rng.randrange(len(PALETTES))]
    big = SIZE * OVER
    image = Image.new("RGB", (big, big), colours[0])
    rng.choice([_sun, _arcs, _stripes, _tiles, _circles, _bars])(ImageDraw.Draw(image), rng, colours, big)
    image = image.resize((SIZE, SIZE), Image.LANCZOS)
    # A little light from the top, so flat shapes read as a printed sleeve.
    light = Image.linear_gradient("L").resize((SIZE, SIZE)).filter(ImageFilter.GaussianBlur(8))
    image = Image.composite(Image.new("RGB", image.size, "#000000"), image, light.point(lambda v: v * 46 // 255))
    return image if size == SIZE else image.resize((size, size), Image.LANCZOS)


@functools.lru_cache(maxsize=None)
def picture(seed, size):
    return jpeg(cover(seed, size))


def jpeg(image):
    out = io.BytesIO()
    image.save(out, "JPEG", quality=92)
    return out.getvalue()


def fill_art_cache(folder):
    """Puts every cover where the app looks for it.

    The app keeps a picture under the SHA-1 of its address (`cache_path` in
    src/images.rs). The addresses are the ones examples/readme_shots.rs gives,
    on a name that never resolves, so a missing cover shows as a blank square.
    """
    folder.mkdir(parents=True, exist_ok=True)
    for seed in COVERS:
        for size in (640, 300, 64):
            url = f"https://covers.invalid/{seed}/{size}"
            (folder / hashlib.sha1(url.encode()).hexdigest()).write_bytes(picture(seed, size))


def write_songs(folder):
    """Writes the fictional local songs: silent, tagged, with their own covers."""
    folder.mkdir(parents=True, exist_ok=True)
    for title, artist, album, seconds in SONGS:
        art = folder / f"{album}.jpg"
        if not art.exists():
            art.write_bytes(picture(album, SIZE))
        command = ["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "anullsrc=r=8000:cl=mono", "-i", str(art)]
        command += ["-map", "0:a", "-map", "1:v", "-t", str(seconds), "-c:a", "libmp3lame", "-b:a", "8k"]
        command += ["-c:v", "copy", "-disposition:v", "attached_pic", "-id3v2_version", "3"]
        for key, value in (("title", title), ("artist", artist), ("album", album)):
            command += ["-metadata", f"{key}={value}"]
        subprocess.run([*command, str(folder / f"{title}.mp3")], check=True)
    for art in folder.glob("*.jpg"):
        art.unlink()
    lines = ["\t".join(map(str, song)) for song in SONGS]
    (folder / "songs.tsv").write_text("\n".join(lines), encoding="utf-8")


if __name__ == "__main__":
    # A sheet of the covers in use, to look them over.
    sheet = Image.new("RGB", (8 * 160, 3 * 160))
    for index, seed in enumerate([*COVERS, *sorted({song[2] for song in SONGS})]):
        sheet.paste(cover(seed, 160), (index % 8 * 160, index // 8 * 160))
    sheet.save(Path("covers-preview.png"))
