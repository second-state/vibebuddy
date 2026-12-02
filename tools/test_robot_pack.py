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


if __name__ == "__main__":
    unittest.main()
