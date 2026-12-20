#!/usr/bin/env python3
"""Writes assets/readings/kanji.txt, the Japanese readings of common kanji,
from the Unicode Consortium's Unihan database.

The filters use it to find a song by its name typed in romaji: "kaibutsu"
finds 怪物. Only the kanji of JIS X 0208 and the Jōyō list are kept, which
covers nearly every name in practice and keeps the file small.

Each line is a kanji, then its readings in katakana, separated by spaces.
Hiragana readings become katakana, as the filters fold them.

Usage: kanji-readings.py <folder with Unihan_Readings.txt and
Unihan_OtherMappings.txt> [output]

Download Unihan.zip from https://www.unicode.org/Public/UCD/latest/ucd/ and
unzip it. Its licence is in assets/readings/LICENSE-Unicode.txt.
"""

import collections
import pathlib
import sys


def katakana(text):
    return "".join(chr(ord(c) + 0x60) if "\u3041" <= c <= "\u3096" else c for c in text)


def main():
    source = pathlib.Path(sys.argv[1])
    out = pathlib.Path(sys.argv[2]) if len(sys.argv) > 2 else (
        pathlib.Path(__file__).resolve().parents[2] / "assets" / "readings" / "kanji.txt"
    )
    fields = collections.defaultdict(dict)
    version = None
    for name in ("Unihan_Readings.txt", "Unihan_OtherMappings.txt"):
        for line in (source / name).read_text(encoding="utf-8").splitlines():
            if line.startswith("# Unicode Version"):
                version = line.removeprefix("# Unicode Version").strip()
            if not line or line.startswith("#"):
                continue
            point, key, value = line.split("\t", 2)
            if key in ("kJapanese", "kJis0", "kJoyoKanji"):
                fields[int(point[2:], 16)][key] = value
    lines = []
    for point in sorted(fields):
        entry = fields[point]
        if "kJapanese" not in entry or not ("kJis0" in entry or "kJoyoKanji" in entry):
            continue
        readings = list(dict.fromkeys(katakana(r) for r in entry["kJapanese"].split()))
        lines.append(" ".join([chr(point), *readings]))
    header = (
        f"# Japanese readings of {len(lines)} kanji, from Unihan (Unicode {version}).\n"
        "# Written by contrib/perscribe/kanji-readings.py; licence in LICENSE-Unicode.txt.\n"
    )
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(header + "\n".join(lines) + "\n", encoding="utf-8", newline="\n")
    print(f"{out}: {len(lines)} kanji")


if __name__ == "__main__":
    main()
