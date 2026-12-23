#!/usr/bin/env python3
"""labyrinth-kernel-modules' packaged files (LAB-79; the program is packages/tools/src/kernel_modules.rs, its tests are Rust): the
four pacman hooks that keep the running kernel's modules until the restart, and their places among the other packages' hooks,
which pacman runs in the order of their names; the unit that removes what was kept at the next start; the package that switches
all of them on; and the sign in /run that the desktop goes by (docs/CONTRACTS.md). Where a hook of another package is installed
on this computer, what the order counts on is checked in its file too; the unit is checked with systemd-analyze when it is there.
Run: python tests/test_kernel_modules.py"""

import os
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TOOLS = ROOT / "packages" / "tools"
PROGRAM = "labyrinth-kernel-modules"
UNIT = PROGRAM + ".service"
SOURCE = (TOOLS / "src" / "kernel_modules.rs").read_text(encoding="utf-8")
RECIPE = (ROOT / "packages" / "pkgbuilds" / "labyrinth-tools" / "PKGBUILD").read_text(encoding="utf-8")
SAVE = "15-labyrinth-kernel-modules-save.hook"
RESTORE = "15-labyrinth-kernel-modules-restore.hook"
INDEX = "65-labyrinth-kernel-modules-index.hook"
SIGN = "zzz-labyrinth-kernel-modules-sign.hook"
LAST = "zzzz-labyrinth-package-hold.hook"
HOOKS = {SAVE: ("PreTransaction", "save"), RESTORE: ("PostTransaction", "restore"), INDEX: ("PostTransaction", "index"),
         SIGN: ("PostTransaction", "sign")}
STOCK = Path("/usr/share/libalpm/hooks")
# the order counts on these (another package's, or Labyrinth's own): before the transaction and after it
BEFORE = ["05-snap-pac-pre.hook", SAVE, "70-dkms-upgrade.hook", "71-dkms-remove.hook"]
AFTER = ["10-linux-modules-post.hook", RESTORE, "35-systemd-enqueue-marked.hook", "36-systemd-modules-load.hook",
         "60-depmod.hook", INDEX, "70-dkms-install.hook", "80-labyrinth-uki-preset.hook", "90-mkinitcpio-install.hook",
         "zz-sbctl.hook", "zz-snap-pac-post.hook", SIGN, LAST]


def lines(text):
    return [l.strip() for l in text.splitlines() if l.strip() and not l.strip().startswith("#")]


def constant(name):
    """A text constant of kernel_modules.rs."""
    return re.search(rf'^(?:pub )?const {name}: &str = "([^"]+)";', SOURCE, re.M).group(1)


class TheHooks(unittest.TestCase):
    def test_each_runs_its_part_for_a_kernel_s_folder_and_stops_no_transaction(self):
        trigger = ["[Trigger]", "Type = Path", "Operation = Install", "Operation = Upgrade", "Operation = Remove",
                   "Target = usr/lib/modules/*/", "Target = !usr/lib/modules/*/?*", "[Action]"]
        for name, (when, command) in HOOKS.items():
            hook = lines((TOOLS / "hooks" / name).read_text(encoding="utf-8"))
            self.assertEqual(hook[:len(trigger)], trigger, name)
            action = [l for l in hook[len(trigger):] if not l.startswith("Description = ")]
            # save and sign look for the running version among the folders pacman gives them
            asks = command in ("save", "sign")
            want = [f"When = {when}", f"Exec = /usr/bin/{PROGRAM} {command}"] + (["NeedsTargets"] if asks else [])
            self.assertEqual(action, want, name + ": no AbortOnFail")
        kmod = STOCK / "60-depmod.hook"
        if kmod.exists():
            stock = lines(kmod.read_text(encoding="utf-8"))
            self.assertEqual(stock[:len(trigger)], trigger, "the folders kmod's hook clears are those the program is asked about")

    def test_they_run_in_their_places_among_the_other_hooks(self):
        for order, when in ((BEFORE, "PreTransaction"), (AFTER, "PostTransaction")):
            self.assertEqual(sorted(order), order, "pacman runs the hooks of one kind in the order of their names")
            for name in order:
                file = TOOLS / "hooks" / name if "labyrinth" in name else STOCK / name
                if file.exists():
                    self.assertIn(f"When = {when}", lines(file.read_text(encoding="utf-8")), name)
                else:
                    self.assertNotIn("labyrinth", name)
        if STOCK.exists():
            names = sorted({SIGN, LAST, *(h.name for h in STOCK.glob("*.hook"))})
            self.assertEqual(names[-2:], [SIGN, LAST], "the sign comes after all but the look at how it ended")


class TheUnit(unittest.TestCase):
    unit = lines((TOOLS / "units" / "system" / UNIT).read_text(encoding="utf-8"))

    def test_it_runs_only_where_something_was_kept(self):
        for line in ("Type=oneshot", f"ExecStart=/usr/bin/{PROGRAM} clean", "WantedBy=multi-user.target",
                     # Arch's kernel-modules-hook would copy the folder of the old version away first
                     "Before=linux-modules-cleanup.service"):
            self.assertIn(line, self.unit)
        modules, kept, aside = constant("MODULES"), constant("KEPT"), constant("ASIDE")
        self.assertTrue(constant("UNFINISHED").startswith(aside))
        self.assertEqual([l for l in self.unit if l.startswith("Condition")],
                         [f"ConditionPathExistsGlob=|{modules}/*/{kept}", f"ConditionPathExistsGlob=|{modules}/{aside}*",
                          f"ConditionPathIsReadWrite={modules}", "ConditionKernelCommandLine=!systemd.volatile=overlay"])
        # these would hide /usr/lib/modules from it or keep it from writing there
        for key in ("ProtectKernelModules", "ProtectSystem"):
            self.assertFalse([l for l in self.unit if l.startswith(key)], key)

    @unittest.skipUnless(shutil.which("systemd-analyze"), "systemd-analyze is not installed")
    def test_never_in_an_older_version_from_the_boot_menu(self):
        """The conditions as systemd evaluates them, on made-up folders and with a kernel command line of each kind."""
        with tempfile.TemporaryDirectory() as tmp:
            conditions = [l.replace("/usr/lib/modules", tmp) for l in self.unit if l.startswith("Condition")]

            def runs(line="root=UUID=1 rw quiet"):
                r = subprocess.run(["systemd-analyze", "condition", *conditions], capture_output=True, text=True, timeout=60,
                                   env=dict(os.environ, SYSTEMD_PROC_CMDLINE=line))
                verdict = r.stderr.strip().splitlines()[-1:]
                self.assertIn(verdict, (["Conditions succeeded."], ["Conditions failed."]), r.stderr)
                return verdict == ["Conditions succeeded."]

            os.mkdir(f"{tmp}/7.3.8-1-cachyos")
            self.assertFalse(runs(), "nothing was kept")
            for name in (constant("ASIDE"), constant("UNFINISHED"), "7.3.8-1-cachyos/" + constant("KEPT")):
                os.mkdir(f"{tmp}/{name}")
                self.assertTrue(runs(), name)
                self.assertFalse(runs("root=UUID=1 ro systemd.volatile=overlay noresume"), name)
                os.rmdir(f"{tmp}/{name}")

    @unittest.skipUnless(shutil.which("systemd-analyze"), "systemd-analyze is not installed")
    def test_systemd_reads_it_without_a_complaint(self):
        with tempfile.TemporaryDirectory() as runtime:
            r = subprocess.run(["systemd-analyze", "verify", "--man=no", str(TOOLS / "units" / "system" / UNIT)],
                               capture_output=True, text=True, timeout=60, env=dict(os.environ, XDG_RUNTIME_DIR=runtime))
            said = [l for l in (r.stdout + r.stderr).splitlines() if UNIT in l and "is not executable" not in l]
            self.assertEqual(said, [], "but that the program is not installed here")


class ThePackage(unittest.TestCase):
    def test_it_brings_the_program_the_hooks_and_the_unit_switched_on(self):
        """The recipe's package() run into a folder, with stand-ins for the built programs: a link in the package switches the
        unit on, so an install that gets it with an update has it too."""
        bins = re.findall(r'^\[\[bin\]\]\nname = "([^"]+)"', (TOOLS / "Cargo.toml").read_text(encoding="utf-8"), re.M)
        self.assertIn(PROGRAM, bins)
        package = re.search(r"^package\(\) \{\n.*?^\}\n", RECIPE, re.M | re.S)
        with tempfile.TemporaryDirectory() as tmp:
            src, pkg = Path(tmp) / "src", Path(tmp) / "pkg"
            (src / "target" / "release").mkdir(parents=True)
            for b in bins:
                (src / "target" / "release" / b).write_text(b, encoding="utf-8")
            subprocess.run(["bash", "-ec", package.group(0) + "package\n"], check=True, timeout=60,
                           env=dict(os.environ, srcdir=str(src), pkgdir=str(pkg), _src=str(TOOLS),
                                    _joined=str(ROOT / "profile" / "joined.txt"),
                                    _first=str(ROOT / "profile" / "packages-1.0.0.txt")))
            self.assertEqual((pkg / "usr/bin" / PROGRAM).read_text(encoding="utf-8"), PROGRAM)
            for name in HOOKS:
                self.assertEqual((pkg / "usr/share/libalpm/hooks" / name).read_bytes(), (TOOLS / "hooks" / name).read_bytes())
            units = pkg / "usr/lib/systemd/system"
            self.assertEqual((units / UNIT).read_bytes(), (TOOLS / "units" / "system" / UNIT).read_bytes())
            link = units / "multi-user.target.wants" / UNIT
            self.assertTrue(link.is_symlink())
            self.assertEqual(os.readlink(link), "../" + UNIT)


class TheContract(unittest.TestCase):
    def test_the_desktop_s_sign_is_the_program_s(self):
        """Yggdrasil asks for a restart while this file is there: its path is a contract, so it changes in both or in neither."""
        sign = constant("REPLACED")
        self.assertEqual(sign, "/run/labyrinth-kernel-replaced")
        for file in ("docs/CONTRACTS.md", "packages/tools/src/doc/labyrinth-kernel-modules.txt", f"packages/tools/hooks/{SIGN}"):
            self.assertTrue(sign in (ROOT / file).read_text(encoding="utf-8"), f"{file} names {sign}")


if __name__ == "__main__":
    unittest.main()
