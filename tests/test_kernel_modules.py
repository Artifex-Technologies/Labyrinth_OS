#!/usr/bin/env python3
"""labyrinth-kernel-modules' packaged files (LAB-79; the program is packages/tools/src/kernel_modules.rs, its tests are Rust): the
four pacman hooks that keep the modules of the kernels that run or start the computer until they are not needed any more, and their
places among the other packages' hooks, which pacman runs in the order of their names; the unit that removes what was kept, and the
one that gives it back at a start first, after an update that was cut short; the package that switches all of them on, and with them
the unit that moves back what a rollback left in another system (LAB-210, packages/tools/src/rollback/left.rs); and the sign
in /run that the desktop goes by (docs/CONTRACTS.md). Where a hook of another package is installed on this computer, what the order
counts on is checked in its file too; the units are checked with systemd-analyze when it is there.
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
EARLY = PROGRAM + "-restore.service"
FINISH = "labyrinth-rollback-finish.service"
ARCH_S = "linux-modules-cleanup.service"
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
BEFORE = ["05-labyrinth-snapshot.hook", SAVE, "70-dkms-upgrade.hook", "71-dkms-remove.hook"]
AFTER = ["10-linux-modules-post.hook", RESTORE, "35-systemd-enqueue-marked.hook", "36-systemd-modules-load.hook",
         "60-depmod.hook", INDEX, "70-dkms-install.hook", "80-labyrinth-uki-preset.hook", "90-mkinitcpio-install.hook",
         "95-labyrinth-boot-removed.hook", "96-labyrinth-boot-programs.hook", "zz-sbctl.hook", "zz-snapshot-labyrinth.hook", SIGN, LAST]


def lines(text):
    return [l.strip() for l in text.splitlines() if l.strip() and not l.strip().startswith("#")]


def unit_file(name):
    return TOOLS / "units" / "system" / name


def conditions(unit, modules):
    """The conditions of a unit's lines, for made-up folders of modules."""
    return [l.replace("/usr/lib/modules", modules) for l in unit if l.startswith("Condition")]


def hold(conditions, line="root=UUID=1 rw quiet"):
    """Whether they hold as systemd evaluates them, with this kernel command line."""
    r = subprocess.run(["systemd-analyze", "condition", *conditions], capture_output=True, text=True, timeout=60,
                       env=dict(os.environ, SYSTEMD_PROC_CMDLINE=line))
    verdict = r.stderr.strip().splitlines()[-1:]
    assert verdict in (["Conditions succeeded."], ["Conditions failed."]), r.stderr
    return verdict == ["Conditions succeeded."]


OLDER_VERSION = "root=UUID=1 ro systemd.volatile=overlay noresume"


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
            # these go by the versions among the folders that pacman gives them
            asks = command in ("save", "restore", "sign")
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
    unit = lines(unit_file(UNIT).read_text(encoding="utf-8"))

    def test_it_runs_only_where_something_was_kept(self):
        for line in ("Type=oneshot", f"ExecStart=/usr/bin/{PROGRAM} clean", "WantedBy=multi-user.target",
                     # Arch's kernel-modules-hook would copy the folder of the old version away first
                     "Before=linux-modules-cleanup.service",
                     # it looks for the kernels in the images there
                     "WantsMountsFor=/boot"):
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
            on = conditions(self.unit, tmp)
            os.mkdir(f"{tmp}/7.3.8-1-cachyos")
            self.assertFalse(hold(on), "nothing was kept")
            for name in (constant("ASIDE"), constant("UNFINISHED"), "7.3.8-1-cachyos/" + constant("KEPT")):
                os.mkdir(f"{tmp}/{name}")
                self.assertTrue(hold(on), name)
                self.assertFalse(hold(on, OLDER_VERSION), name)
                os.rmdir(f"{tmp}/{name}")

    @unittest.skipUnless(shutil.which("systemd-analyze"), "systemd-analyze is not installed")
    def test_systemd_reads_them_without_a_complaint(self):
        with tempfile.TemporaryDirectory() as runtime:
            for unit in (UNIT, EARLY, FINISH):
                r = subprocess.run(["systemd-analyze", "verify", "--man=no", str(unit_file(unit))],
                                   capture_output=True, text=True, timeout=60, env=dict(os.environ, XDG_RUNTIME_DIR=runtime))
                said = [l for l in (r.stdout + r.stderr).splitlines() if unit in l and "is not executable" not in l]
                self.assertEqual(said, [], "but that the program is not installed here")


class ArchSHook(unittest.TestCase):
    """The service of Arch's kernel-modules-hook takes away each folder that no package owns: also the one where the modules are kept
    of the kernel that the image on /boot has, when another kernel runs."""
    drop_in = lines(unit_file(ARCH_S + ".d/10-labyrinth.conf").read_text(encoding="utf-8"))

    def test_its_service_waits_while_modules_are_kept(self):
        self.assertEqual(self.drop_in, ["[Unit]", f"ConditionPathExistsGlob=!{constant('MODULES')}/*/{constant('KEPT')}"])
        # what is not needed any more is gone before it asks
        self.assertIn("Before=" + ARCH_S, TheUnit.unit)

    @unittest.skipUnless(shutil.which("systemd-analyze"), "systemd-analyze is not installed")
    def test_as_systemd_evaluates_it(self):
        with tempfile.TemporaryDirectory() as tmp:
            on = conditions(self.drop_in, tmp)
            os.mkdir(f"{tmp}/7.3.8-1-cachyos")
            self.assertTrue(hold(on), "nothing is kept")
            os.mkdir(f"{tmp}/7.3.8-1-cachyos/" + constant("KEPT"))
            self.assertFalse(hold(on))


class TheEarlyUnit(unittest.TestCase):
    """After an update that was cut short the replaced kernel starts once more. Before anything asks for a driver it has its
    modules again: without them that start waits 90 s for zram's device, has no firewall, no network and no NVIDIA driver."""
    unit = lines(unit_file(EARLY).read_text(encoding="utf-8"))

    def test_it_comes_before_everything_that_loads_a_module(self):
        for line in ("Type=oneshot", f"ExecStart=/usr/bin/{PROGRAM} start", "WantedBy=sysinit.target",
                     # the start goes on when a slow disk needs longer; the other unit tries again. /boot's device shows only after
                     # this one, and systemd waits 90 s for it
                     "TimeoutStartSec=45",
                     # without this it would wait for sysinit.target, which waits for it
                     "DefaultDependencies=no", "Conflicts=shutdown.target",
                     # where the kernel command line has the root read-only at first
                     "After=systemd-remount-fs.service",
                     # zram's generator has asked for its module before any unit, and nothing asks again
                     "ExecStartPost=-/usr/bin/modprobe -abq zram"):
            self.assertIn(line, self.unit)
        before = {u for l in self.unit if l.startswith("Before=") for u in l[len("Before="):].split()}
        self.assertLessEqual({"kmod-static-nodes.service", "systemd-modules-load.service", "systemd-udevd.service",
                              "systemd-udev-trigger.service", "sysinit.target", "shutdown.target"}, before)
        # systemd's own units ask for these by themselves, each as soon as something wants it
        self.assertLessEqual({f"modprobe@{m}.service" for m in ("configfs", "dm_mod", "efi_pstore", "fuse", "loop")}, before)
        self.assertIn("ConditionPathIsReadWrite=" + constant("MODULES"), self.unit, "it moves files there")
        # they make it wait for /tmp, which waits for the swap on zram
        self.assertFalse([l for l in self.unit if l.startswith(("PrivateTmp", "ProtectKernelModules", "ProtectSystem"))])

    @unittest.skipUnless(shutil.which("systemd-analyze"), "systemd-analyze is not installed")
    def test_it_runs_only_when_something_of_the_running_kernel_may_be_put_aside(self):
        """So no other start is a moment slower for it. The conditions as systemd evaluates them, on made-up folders."""
        aside, kept = constant("ASIDE"), constant("KEPT")
        with tempfile.TemporaryDirectory() as tmp:
            on = conditions(self.unit, tmp)
            own = f"{tmp}/{os.uname().release}"
            self.assertFalse(hold(on), "no modules at all")
            for folder in (f"{tmp}/{aside}", f"{own}/{kept}"):
                os.makedirs(folder)
                self.assertTrue(hold(on), folder)
                self.assertFalse(hold(on, OLDER_VERSION), folder)
                # pacman had taken some of its modules, and not yet this one
                Path(own).mkdir(exist_ok=True)
                Path(own, constant("ORDER")).touch()
                self.assertTrue(hold(on), folder)
                shutil.rmtree(own)
                shutil.rmtree(f"{tmp}/{aside}", ignore_errors=True)
            # after an update as it should be, another kernel runs, whose modules are there: what was kept is the old one's
            os.makedirs(f"{tmp}/1.0-replaced/{kept}")
            Path(own).mkdir()
            Path(own, constant("ORDER")).touch()
            self.assertFalse(hold(on), "the kernel after the update")


class WhatARollbackLeft(unittest.TestCase):
    """The swap file and the snapshots back from a system that a rollback set aside, before the swap is turned on."""
    unit = lines(unit_file(FINISH).read_text(encoding="utf-8"))

    def test_it_comes_before_the_swap_and_holds_no_start_up(self):
        for line in ("Type=oneshot", "ExecStart=/usr/bin/labyrinth-rollback finish --at-start", "WantedBy=sysinit.target",
                     # it is wanted by a target that is asked for again and again: one look a start, and one line in the journal
                     "RemainAfterExit=yes", "TimeoutStartSec=45",
                     # without this it would wait for sysinit.target, which waits for it
                     "DefaultDependencies=no", "Conflicts=shutdown.target",
                     "After=systemd-remount-fs.service"):
            self.assertIn(line, self.unit)
        before = {u for l in self.unit if l.startswith("Before=") for u in l[len("Before="):].split()}
        # (snapper and everything else comes after sysinit.target)
        self.assertEqual({"swap-swapfile.swap", "swap.target", "sysinit.target", "shutdown.target"}, before)

    @unittest.skipUnless(shutil.which("systemd-analyze"), "systemd-analyze is not installed")
    def test_it_runs_only_when_one_of_the_two_may_be_missing(self):
        """The conditions as systemd evaluates them, on made-up folders."""
        with tempfile.TemporaryDirectory() as tmp:
            on = [re.sub(r"(=\|?!?)/(swap/swapfile|\.snapshots)?$", rf"\g<1>{tmp}/\2", l) for l in self.unit if l.startswith("Condition")]
            self.assertEqual(sum(tmp in l for l in on), 3, on)
            swap, snapshots = Path(tmp, "swap"), Path(tmp, ".snapshots")
            self.assertTrue(hold(on), "neither")
            self.assertFalse(hold(on, OLDER_VERSION), "its folders are empty, and not for that")
            swap.mkdir()
            snapshots.mkdir()
            self.assertTrue(hold(on), "the empty folders of a copy")
            (swap / "swapfile").touch()
            self.assertTrue(hold(on), "no snapshots")
            (snapshots / "1").mkdir()
            self.assertFalse(hold(on), "both are there")
            (swap / "swapfile").unlink()
            self.assertTrue(hold(on), "no swap file")


class ThePackage(unittest.TestCase):
    def test_it_brings_the_program_the_hooks_and_the_units_switched_on(self):
        """The recipe's package() run into a folder, with stand-ins for the built programs: a link in the package switches a
        unit on, so an install that gets it with an update has it too."""
        bins = re.findall(r'^\[\[bin\]\]\nname = "([^"]+)"', (TOOLS / "Cargo.toml").read_text(encoding="utf-8"), re.M)
        self.assertIn(PROGRAM, bins)
        package = re.search(r"^package\(\) \{\n.*?^\}\n", RECIPE, re.M | re.S)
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
            self.assertEqual((pkg / "usr/bin" / PROGRAM).read_text(encoding="utf-8"), PROGRAM)
            for name in HOOKS:
                self.assertEqual((pkg / "usr/share/libalpm/hooks" / name).read_bytes(), (TOOLS / "hooks" / name).read_bytes())
            units = pkg / "usr/lib/systemd/system"
            for unit, target in ((UNIT, "multi-user.target"), (EARLY, "sysinit.target"), (FINISH, "sysinit.target")):
                self.assertEqual((units / unit).read_bytes(), unit_file(unit).read_bytes())
                link = units / f"{target}.wants" / unit
                self.assertTrue(link.is_symlink())
                self.assertEqual(os.readlink(link), "../" + unit)
            drop_in = ARCH_S + ".d/10-labyrinth.conf"
            self.assertEqual((units / drop_in).read_bytes(), unit_file(drop_in).read_bytes())

    def test_what_a_start_after_a_power_cut_needs_is_written_out_before_the_next_package(self):
        """pacman unpacks the kernel's package right after this one: a program without content gives no kernel its modules back."""
        scriptlet = (ROOT / "packages/pkgbuilds/labyrinth-tools/labyrinth-tools.install").read_text(encoding="utf-8")
        with tempfile.TemporaryDirectory() as root:
            said = subprocess.run(["bash", "-c", f'{scriptlet}\nsync() {{ printf "%s\\n" "$@" >&3; }}; cd {root}; post_upgrade 1.2.0-1 3>&1 >&2'],
                                  stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, timeout=60).stdout.split()
        self.assertEqual(said[0], "-d")
        for file in (f"usr/bin/{PROGRAM}", f"usr/lib/systemd/system/{EARLY}", "usr/bin/labyrinth-package-hold",
                     "usr/lib/systemd/system/labyrinth-update-look.service",
                     # the links that switch the two units on
                     "usr/lib/systemd/system/sysinit.target.wants", "usr/lib/systemd/system/multi-user.target.wants"):
            self.assertIn(file, said)


class TheContract(unittest.TestCase):
    def test_the_desktop_s_sign_is_the_program_s(self):
        """Yggdrasil asks for a restart while this file is there: its path is a contract, so it changes in both or in neither."""
        sign = constant("REPLACED")
        self.assertEqual(sign, "/run/labyrinth-kernel-replaced")
        for file in ("docs/CONTRACTS.md", "packages/tools/src/doc/labyrinth-kernel-modules.txt", f"packages/tools/hooks/{SIGN}"):
            self.assertTrue(sign in (ROOT / file).read_text(encoding="utf-8"), f"{file} names {sign}")


if __name__ == "__main__":
    unittest.main()
