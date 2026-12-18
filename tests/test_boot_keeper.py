#!/usr/bin/env python3
"""labyrinth-boot-keeper's packaged files (LAB-136; the program is packages/tools/src/boot_keeper.rs, its tests are Rust): the
path unit on /.snapshots and its service, the hibernation guard, the generator, the pacman hook that writes a kernel's unified
kernel image preset before mkinitcpio's own hook, and the tmpfiles.d line of the image folder. All of them act only on a
system that starts through systemd-boot (/etc/kernel/cmdline), so a system on GRUB gets nothing new. Reads the files; the
units are checked with systemd-analyze when it is there. Run: python tests/test_boot_keeper.py"""

import os
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TOOLS = ROOT / "packages" / "tools"
UNITS = TOOLS / "units" / "system"
HOOK = "80-labyrinth-uki-preset.hook"
RECIPE = ROOT / "packages" / "pkgbuilds" / "labyrinth-tools" / "PKGBUILD"
KEEPER = ("labyrinth-boot-keeper.path", "labyrinth-boot-keeper.service")
GUARD = "labyrinth-boot-guard.service"
# a snapshot entry's command line (boot::snapshot_line) and the system's own
SNAPSHOT_LINE = "root=UUID=1 rootflags=subvol=@/.snapshots/5/snapshot quiet ro systemd.volatile=overlay noresume"
SYSTEM_LINE = "root=UUID=1 rootflags=subvol=@ rw quiet resume=UUID=1 resume_offset=533760"


def lines(text):
    return [l.strip() for l in text.splitlines() if l.strip() and not l.strip().startswith("#")]


def unit(name):
    return lines((UNITS / name).read_text(encoding="utf-8"))


class TheUnits(unittest.TestCase):
    def test_the_keeper_follows_the_snapshots_outside_an_older_version(self):
        path, service = (unit(n) for n in KEEPER)
        self.assertIn("PathChanged=/.snapshots", path)
        self.assertIn("Unit=labyrinth-boot-keeper.service", path)
        self.assertIn("WantedBy=paths.target", path)
        self.assertIn("Type=oneshot", service)
        self.assertIn("ExecStart=/usr/bin/labyrinth-boot-keeper sync", service)
        self.assertIn("RequiresMountsFor=/boot /.snapshots", service)
        for name, text in zip(KEEPER, (path, service)):
            self.assertIn("ConditionPathExists=/etc/kernel/cmdline", text, name + ": systemd-boot only")
            self.assertIn("ConditionKernelCommandLine=!systemd.volatile=overlay", text, name + ": never in an older version")

    def test_the_guard_runs_in_an_older_version_before_the_local_file_systems(self):
        guard = unit(GUARD)
        for line in ("ConditionKernelCommandLine=systemd.volatile=overlay", "ConditionPathExists=/etc/kernel/cmdline",
                     "DefaultDependencies=no", "Before=local-fs-pre.target shutdown.target", "Wants=local-fs-pre.target",
                     "Conflicts=shutdown.target", "Type=oneshot", "ExecStart=/usr/bin/labyrinth-boot-keeper guard",
                     "WantedBy=sysinit.target"):
            self.assertIn(line, guard)

    @unittest.skipUnless(shutil.which("systemd-analyze"), "systemd-analyze is not installed")
    def test_the_command_line_decides_which_of_them_runs(self):
        """Each unit's kernel command line conditions, evaluated by systemd with a snapshot entry's line and the system's own
        as the kernel's (SYSTEMD_PROC_CMDLINE). The path condition is left out: it is this computer's /etc."""
        for line, keeper, guard in ((SNAPSHOT_LINE, False, True), (SYSTEM_LINE, True, False)):
            for name, want in ((KEEPER[0], keeper), (KEEPER[1], keeper), (GUARD, guard)):
                conditions = [l for l in unit(name) if l.startswith("ConditionKernelCommandLine=")]
                self.assertTrue(conditions, name)
                r = subprocess.run(["systemd-analyze", "condition", *conditions], env=dict(os.environ, SYSTEMD_PROC_CMDLINE=line),
                                   capture_output=True, text=True, timeout=60)
                verdict = r.stderr.strip().splitlines()[-1:]
                self.assertIn(verdict, (["Conditions succeeded."], ["Conditions failed."]), (name, r.stderr))
                self.assertEqual(verdict == ["Conditions succeeded."], want, (name, line, r.stderr))

    @unittest.skipUnless(shutil.which("systemd-analyze"), "systemd-analyze is not installed")
    def test_systemd_reads_them_without_a_complaint(self):
        """systemd-analyze verify, as scripts/release-check.sh does for the image's units: what it says only because the
        program is not installed here, or a unit they name is not, is left out."""
        noise = re.compile(r"Can.t show|'\(man\)'|Failed to (create|load)|not-found|No such file|Unit .* not found|Cannot find|"
                           r"manager.*not|Transport|Failed to connect|is not executable|Command .* (is not|not found)|"
                           r"Failed to prepare|Failed to lookup|Failed to initialize")
        with tempfile.TemporaryDirectory() as runtime:
            for name in (*KEEPER, GUARD):
                r = subprocess.run(["systemd-analyze", "verify", "--man=no", str(UNITS / name)], capture_output=True, text=True,
                                   timeout=60, env=dict(os.environ, XDG_RUNTIME_DIR=runtime))
                said = [l for l in (r.stdout + r.stderr).splitlines() if l.strip() and not noise.search(l)]
                self.assertEqual(said, [], name)


class TheHook(unittest.TestCase):
    def test_it_writes_a_new_kernel_s_preset_before_mkinitcpio_s_hook(self):
        hook = (TOOLS / "hooks" / HOOK).read_text(encoding="utf-8")
        for line in ("Type = Path", "Operation = Install", "Operation = Upgrade", "Target = usr/lib/modules/*/vmlinuz",
                     "When = PostTransaction", "Exec = /usr/bin/labyrinth-boot-keeper preset"):
            self.assertIn("\n" + line + "\n", hook, line)
        self.assertNotIn("Operation = Remove", hook)
        # pacman runs the hooks of one kind in the order of their file names
        self.assertLess(HOOK, "90-mkinitcpio-install.hook")
        stock = Path("/usr/share/libalpm/hooks/90-mkinitcpio-install.hook")
        if stock.exists():
            text = stock.read_text(encoding="utf-8")
            self.assertIn("Target = usr/lib/modules/*/vmlinuz", text, "the same kernels start mkinitcpio's hook")
            self.assertIn("When = PostTransaction", text)


class ThePackage(unittest.TestCase):
    def setUp(self):
        self.recipe = RECIPE.read_text(encoding="utf-8")

    def test_it_installs_the_program_the_generator_the_units_and_the_hook(self):
        cargo = (TOOLS / "Cargo.toml").read_text(encoding="utf-8")
        for b in ("labyrinth-boot-keeper", "labyrinth-boot-generator"):
            self.assertRegex(cargo, rf'\[\[bin\]\]\nname = "{b}"\npath = "src/bin/{b}.rs"')
        loop = re.search(r"^\s*for b in (.*?); do\s*\n\s*install -Dm755 .*?/usr/bin/\$b", self.recipe, re.M | re.S)
        self.assertIn("labyrinth-boot-keeper", loop.group(1).replace("\\\n", " ").split())
        self.assertIn('install -Dm755 "$srcdir/target/release/labyrinth-boot-generator" '
                      '"$pkgdir/usr/lib/systemd/system-generators/labyrinth-boot-generator"', self.recipe)
        units = re.search(r"^\s*for u in (labyrinth-appnet\.service .*?); do\s*\n\s*install -Dm644 \"\$_src/units/system/\$u\"",
                          self.recipe, re.M | re.S)
        self.assertTrue(units, "the system units' loop")
        for name in (*KEEPER, GUARD):
            self.assertIn(name, units.group(1).replace("\\\n", " ").split())
        for target, name in (("paths.target", KEEPER[0]), ("sysinit.target", GUARD)):
            self.assertIn(f'ln -s ../{name} "$pkgdir/usr/lib/systemd/system/{target}.wants/{name}"', self.recipe)
        self.assertNotIn(".wants/labyrinth-boot-keeper.service", self.recipe, "the path unit starts the service")
        self.assertIn(f'install -Dm644 "$_src/hooks/{HOOK}" "$pkgdir/usr/share/libalpm/hooks/{HOOK}"', self.recipe)

    def test_the_image_folder_comes_back_at_a_start(self):
        files = subprocess.run([str(ROOT / "scripts" / "system-files.sh")], check=True, capture_output=True,
                               text=True).stdout.split()
        self.assertIn("/etc/tmpfiles.d/labyrinth-boot.conf", files, "labyrinth-system-files ships it")
        conf = ROOT / "profile" / "airootfs" / "etc" / "tmpfiles.d" / "labyrinth-boot.conf"
        self.assertEqual(lines(conf.read_text(encoding="utf-8")), ["d /var/lib/labyrinth/boot 0700 root root -"])
        self.assertIn('pub const IMAGES: &str = "/var/lib/labyrinth/boot";', (TOOLS / "src" / "boot.rs").read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()
