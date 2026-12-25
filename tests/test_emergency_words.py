#!/usr/bin/env python3
"""The words of a start that ends in the emergency mode (LAB-215): profile/airootfs/usr/lib/systemd/system/emergency.service.d/
10-labyrinth.conf. They have to fit on a text screen together with systemd's own, name things by the names they have elsewhere
(the stick's menu entry, docs/RESCUE.md), and need nothing that is missing in the start-up image. That systemd takes the file is
checked with systemd-analyze when it is there. Run: python tests/test_emergency_words.py"""

import os
import re
import shlex
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DROP_IN = ROOT / "profile/airootfs/usr/lib/systemd/system/emergency.service.d/10-labyrinth.conf"
STOCK = Path("/usr/lib/systemd/system/emergency.service")


def settings():
    """The file's settings, each with its continued lines joined as systemd joins them."""
    text = "\n".join(l for l in DROP_IN.read_text(encoding="utf-8").splitlines() if not l.startswith("#"))
    return [l for l in re.sub(r"\\\n\s*", " ", text).splitlines() if l]


def command():
    section, line = settings()
    assert section == "[Service]", section
    key, value = line.split("=", 1)
    assert key == "ExecStartPre", key
    return shlex.split(value)


class EmergencyWords(unittest.TestCase):
    def test_only_printf_runs_and_its_failure_stops_nothing(self):
        program, form, *words = command()
        self.assertEqual(program, "-/usr/bin/printf", "the - : without it a missing printf would end the emergency mode")
        self.assertEqual(form, r"%%s\n", "systemd takes a single % for one of its own words")
        self.assertFalse([w for w in words if "%" in w or "$" in w or "\\" in w], "systemd or printf would change these")

    def test_the_words_fit_on_a_text_screen_beside_systemds(self):
        words = command()[2:]
        self.assertLessEqual(max(map(len, words)), 79)
        self.assertLessEqual(len(words), 19, "systemd's own need six of the 25 lines")
        self.assertTrue(all(w.isascii() for w in words), "the start-up image's font may have no more")

    def test_they_name_what_there_is(self):
        words = " ".join(" ".join(command()[2:]).split())
        entry = (ROOT / "profile/efiboot/loader/entries/05-archiso-rescue-linux.conf").read_text(encoding="utf-8")
        guide = (ROOT / "docs/RESCUE.md").read_text(encoding="utf-8")
        for name in ("Labyrinth OS rescue",):
            self.assertIn(name, words)
            self.assertIn(name, entry)
            self.assertIn(name, guide)
        for way in ("put it back", "the other kernel", "an older version", "the Labyrinth USB stick", "hold the space bar"):
            self.assertIn(way, words)
        kernels = (ROOT / "profile/packages.base").read_text(encoding="utf-8").split()
        self.assertIn("linux-cachyos-lts", kernels, 'the words say that the other kernel\'s name has "lts" in it')

    @unittest.skipUnless(shutil.which("systemd-analyze") and STOCK.is_file(), "no systemd here")
    def test_systemd_takes_it(self):
        with tempfile.TemporaryDirectory() as d:
            shutil.copy(STOCK, d)
            shutil.copytree(DROP_IN.parent, Path(d) / DROP_IN.parent.name)
            r = subprocess.run(["systemd-analyze", "verify", "--man=no", "--recursive-errors=no", f"{d}/emergency.service"],
                               capture_output=True, text=True, timeout=60, env=dict(os.environ, SYSTEMD_UNIT_PATH=f"{d}:"))
            self.assertNotIn("10-labyrinth.conf", r.stderr)
            self.assertEqual(r.returncode, 0, r.stderr)


if __name__ == "__main__":
    unittest.main()
