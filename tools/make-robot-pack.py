#!/usr/bin/env python3
"""Build characters/robot/pack.bin: the built-in voice's five lines as a Character pack.

Usage:
    tools/make-robot-pack.py

Each line is voices/jessica/<occasion>.pcm, one line per occasion. The pack has no look, so the box draws the
robot. Run it again after the lines in voices/jessica change; tools/test_robot_pack.py checks that the committed
pack matches them.
"""

from __future__ import annotations

import sys
from pathlib import Path

import character_pack

REPO = Path(__file__).resolve().parent.parent
VOICE = REPO / "voices" / "jessica"
PACK = REPO / "characters" / "robot" / "pack.bin"


def build() -> bytes:
    return character_pack.build("robot", {path.stem: [character_pack.read_pcm(path)] for path in sorted(VOICE.glob("*.pcm"))})


def main(argv: list[str]) -> None:
    if len(argv) != 1:
        sys.exit(__doc__)
    pack = build()
    PACK.write_bytes(pack)
    print(f"{PACK.relative_to(REPO)}: {len(pack)} bytes")


if __name__ == "__main__":
    main(sys.argv)
