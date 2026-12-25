#!/usr/bin/env python3
"""labyrinth-hibernate-rng.service (LAB-158, docs/HARDWARE.md, "Hibernation on a computer with a TPM"): before the memory is
written to the disk, the TPM is taken out of the kernel's random number sources. Here: which source is taken out and which is
left (the unit's own two commands, run on made-up files), that it comes before each way to hibernate and can stop none of them,
and that the package pulls it in.
Run: python tests/test_hibernate_rng.py"""

import os
import re
import shlex
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TOOLS = ROOT / "packages" / "tools"
NAME = "labyrinth-hibernate-rng.service"
UNIT = TOOLS / "units" / "system" / NAME
RECIPE = ROOT / "packages" / "pkgbuilds" / "labyrinth-tools" / "PKGBUILD"
# the kernel's random number source, by name (drivers/char/hw_random/core.c); "none" takes the one in use out
CURRENT = "/sys/class/misc/hw_random/rng_current"
# systemd's services that write the memory to a disk
SLEEP = {"systemd-hibernate.service", "systemd-hybrid-sleep.service", "systemd-suspend-then-hibernate.service"}


def settings():
    """The unit's lines as {name: [values]}."""
    found = {}
    for line in UNIT.read_text(encoding="utf-8").splitlines():
        if "=" in line and not line.startswith("#"):
            name, _, value = line.partition("=")
            found.setdefault(name, []).append(value)
    return found


class TheUnit(unittest.TestCase):
    def setUp(self):
        self.unit = settings()

    def source_after(self, source):
        """What is in the kernel's file once the unit has run on a computer whose random number source is `source`."""
        self.assertEqual(self.unit["StandardOutput"], ["file:" + CURRENT])
        with tempfile.TemporaryDirectory() as tmp:
            current = Path(tmp) / "rng_current"
            current.write_text(source, encoding="utf-8")
            # as systemd starts them: ExecCondition first, and ExecStart only when that ends with 0; both write to the file
            for kind in ("ExecCondition", "ExecStart"):
                self.assertEqual(len(self.unit[kind]), 1, kind)
                argv = [str(current) if a == CURRENT else a for a in shlex.split(self.unit[kind][0])]
                with open(current, "r+", encoding="utf-8") as out:
                    code = subprocess.run(argv, stdout=out, timeout=10).returncode
                if code != 0:
                    self.assertEqual((kind, code), ("ExecCondition", 1), "1 to 254 there: systemd skips the rest, no failure")
                    break
            # the kernel reads the name up to the newline
            return current.read_text(encoding="utf-8").splitlines()[0] if source else current.read_text(encoding="utf-8")

    def test_only_a_tpm_is_taken_out(self):
        for source in ("tpm-rng-0\n", "tpm-rng-1\n", "tpm-rng-12\n"):
            self.assertEqual(self.source_after(source), "none", source)
        # a virtual machine's, boards' own, none, no line at all, and a name that only holds a TPM's
        for source in ("virtio_rng.0\n", "intel-rng\n", "amd\n", "ccp-1-rng\n", "none\n", "not-tpm-rng-0\n", "tpm\n"):
            self.assertEqual(self.source_after(source), source.strip(), source)
        self.assertEqual(self.source_after(""), "")

    def test_it_runs_before_each_way_to_hibernate_and_stops_none(self):
        self.assertEqual({s for line in self.unit["Before"] for s in line.split()}, SLEEP)
        self.assertEqual(self.unit["Type"], ["oneshot"], "the sleep services wait until it has ended")
        self.assertEqual(self.unit["ConditionPathExists"], [CURRENT])
        # a hibernation waits for it no longer than that, also when the TPM does not answer
        self.assertLessEqual(int(self.unit["TimeoutStartSec"][0]), 10)
        for name in ("RequiredBy", "Requires", "BindsTo", "FailureAction", "OnFailure", "RemainAfterExit"):
            self.assertNotIn(name, self.unit)
        # a suspend alone leaves the TPM where it is: it writes nothing to a disk
        self.assertNotIn("systemd-suspend.service", UNIT.read_text(encoding="utf-8"))

    @unittest.skipUnless(shutil.which("systemd-analyze"), "systemd-analyze is not installed")
    def test_systemd_reads_it_without_a_complaint(self):
        with tempfile.TemporaryDirectory() as runtime:
            r = subprocess.run(["systemd-analyze", "verify", "--man=no", str(UNIT)], capture_output=True, text=True, timeout=60,
                               env=dict(os.environ, XDG_RUNTIME_DIR=runtime))
        self.assertEqual([l for l in (r.stdout + r.stderr).splitlines() if NAME in l], [])

    def test_the_package_pulls_it_in(self):
        """The recipe's package() is run into a folder here, with stand-ins for the built programs."""
        package = re.search(r"^package\(\) \{\n.*?^\}\n", RECIPE.read_text(encoding="utf-8"), re.M | re.S)
        self.assertTrue(package, "the recipe's package()")
        bins = re.findall(r'^\[\[bin\]\]\nname = "([^"]+)"', (TOOLS / "Cargo.toml").read_text(encoding="utf-8"), re.M)
        with tempfile.TemporaryDirectory() as tmp:
            src, pkg = Path(tmp) / "src", Path(tmp) / "pkg"
            for built in (src / "target" / "release", src / "static" / "x86_64-unknown-linux-gnu" / "release"):
                built.mkdir(parents=True)
                for b in bins:
                    (built / b).write_text(b, encoding="utf-8")
            subprocess.run(["bash", "-ec", package.group(0) + "package\n"], check=True, timeout=60,
                           env=dict(os.environ, CARCH="x86_64", srcdir=str(src), pkgdir=str(pkg), _src=str(TOOLS),
                                    _joined=str(ROOT / "profile" / "joined.txt"),
                                    _first=str(ROOT / "profile" / "packages-1.0.0.txt")))
            units = pkg / "usr" / "lib" / "systemd" / "system"
            # beside it the other unit that comes before a hibernation (tests/test_boot_keeper.py)
            for name in (NAME, "labyrinth-boot-menu-hide.service"):
                self.assertEqual((units / name).read_bytes(), UNIT.with_name(name).read_bytes())
                links = {p.parent.name: p for p in units.glob(f"*/{name}")}
                self.assertEqual(set(links), {s + ".wants" for s in SLEEP}, "wanted, required by none")
                for link in links.values():
                    self.assertTrue(link.is_symlink() and not os.path.isabs(os.readlink(link)), link)
                    self.assertEqual(link.resolve(), (units / name).resolve())


if __name__ == "__main__":
    unittest.main()
