#!/usr/bin/env python3
"""The committed robot pack must be the built-in voice's lines as they are now (tools/make-robot-pack.py)."""

from __future__ import annotations

import importlib.util
import unittest
from pathlib import Path

spec = importlib.util.spec_from_file_location("make_robot_pack", Path(__file__).with_name("make-robot-pack.py"))
make_robot_pack = importlib.util.module_from_spec(spec)
spec.loader.exec_module(make_robot_pack)


class RobotPack(unittest.TestCase):
    def test_the_committed_pack_matches_the_built_in_lines(self) -> None:
        self.assertEqual(
            make_robot_pack.PACK.read_bytes(),
            make_robot_pack.build(),
            "run tools/make-robot-pack.py",
        )

    def test_it_has_five_lines_and_no_look(self) -> None:
        pack = make_robot_pack.PACK.read_bytes()
        self.assertEqual(pack[:4], b"VBCP")
        self.assertEqual(int.from_bytes(pack[4:8], "little"), 1, "version 1: no look")
        self.assertEqual(pack[16:21], b"robot")
        self.assertEqual(int.from_bytes(pack[54:56], "little"), 5)

    def test_each_line_lasts_as_long_as_the_built_in_one(self) -> None:
        # The built-in lines are 24 kHz stereo; read as 16 kHz mono they would play three times too slow.
        pack = make_robot_pack.PACK.read_bytes()
        for slot, path in enumerate(sorted(make_robot_pack.VOICE.glob("*.pcm"))):
            occasion = make_robot_pack.character_pack.OCCASIONS.index(path.stem)
            first = int.from_bytes(pack[56 + occasion * 4 : 58 + occasion * 4], "little")
            samples = int.from_bytes(pack[132 + first * 8 : 136 + first * 8], "little")
            seconds = path.stat().st_size / 4 / make_robot_pack.SOURCE_RATE
            self.assertAlmostEqual(samples / 16000, seconds, delta=0.01, msg=path.stem)


if __name__ == "__main__":
    unittest.main()
