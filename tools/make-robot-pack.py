#!/usr/bin/env python3
"""Build characters/robot/pack.bin: the built-in voice's five lines as a Character pack.

Usage:
    tools/make-robot-pack.py

Each line is voices/jessica/<occasion>.pcm, one line per occasion: 24 kHz, 16-bit, stereo, which this script makes
16 kHz mono, as a Character pack holds. The pack has no look, so the box draws the robot. Run it again after the lines in voices/jessica change; tools/test_robot_pack.py checks that the committed
pack matches them.
"""

from __future__ import annotations

import array
import sys
from pathlib import Path

import character_pack

REPO = Path(__file__).resolve().parent.parent
VOICE = REPO / "voices" / "jessica"
PACK = REPO / "characters" / "robot" / "pack.bin"
SOURCE_RATE = 24_000


def mono_16k(pcm: bytes) -> list[int]:
    """24 kHz stereo to 16 kHz mono: the channels averaged, then linear interpolation (as vibeplay-app/tools/make-sounds.py)."""
    stereo = array.array("h", pcm)
    if sys.byteorder != "little":
        stereo.byteswap()
    mono = [(stereo[i] + stereo[i + 1]) // 2 for i in range(0, len(stereo) - 1, 2)]
    out = []
    for n in range(len(mono) * character_pack.SAMPLE_RATE // SOURCE_RATE):
        at = n * SOURCE_RATE / character_pack.SAMPLE_RATE
        i = int(at)
        following = mono[min(i + 1, len(mono) - 1)]
        out.append(round(mono[i] + (following - mono[i]) * (at - i)))
    return out


def build() -> bytes:
    return character_pack.build("robot", {path.stem: [mono_16k(path.read_bytes())] for path in sorted(VOICE.glob("*.pcm"))})


def main(argv: list[str]) -> None:
    if len(argv) != 1:
        sys.exit(__doc__)
    pack = build()
    PACK.write_bytes(pack)
    print(f"{PACK.relative_to(REPO)}: {len(pack)} bytes")


if __name__ == "__main__":
    main(sys.argv)
