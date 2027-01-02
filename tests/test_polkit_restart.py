#!/usr/bin/env python3
"""polkit is started again after a crash (LAB-288): profile/airootfs/usr/lib/systemd/system/polkit.service.d/10-labyrinth.conf. A
drop-in with a mistake in it is only a line in the journal, so systemd is asked whether it takes this one, when it is there.
Run: python tests/test_polkit_restart.py"""

import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DROP_IN = ROOT / "profile/airootfs/usr/lib/systemd/system/polkit.service.d/10-labyrinth.conf"
STOCK = Path("/usr/lib/systemd/system/polkit.service")


class PolkitRestart(unittest.TestCase):
    def test_it_sets_nothing_else(self):
        lines = [l for l in DROP_IN.read_text(encoding="utf-8").splitlines() if l and not l.startswith("#")]
        # not "always": an administrator who stops polkit means it
        self.assertEqual(lines, ["[Service]", "Restart=on-failure"])

    def test_the_package_has_it(self):
        r = subprocess.run([ROOT / "scripts/system-files.sh"], capture_output=True, text=True, timeout=60, check=True)
        self.assertIn("/usr/lib/systemd/system/polkit.service.d/10-labyrinth.conf", r.stdout.splitlines())

    @unittest.skipUnless(shutil.which("systemd-analyze") and STOCK.is_file(), "no systemd or no polkit here")
    def test_systemd_takes_it(self):
        with tempfile.TemporaryDirectory() as d:
            shutil.copy(STOCK, d)
            shutil.copytree(DROP_IN.parent, Path(d) / DROP_IN.parent.name)
            r = subprocess.run(["systemd-analyze", "verify", "--man=no", "--recursive-errors=no", f"{d}/polkit.service"],
                               capture_output=True, text=True, timeout=60, env=dict(os.environ, SYSTEMD_UNIT_PATH=f"{d}:"))
            self.assertNotIn("10-labyrinth.conf", r.stderr)
            self.assertEqual(r.returncode, 0, r.stderr)


if __name__ == "__main__":
    unittest.main()
