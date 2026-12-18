#!/usr/bin/env python3
"""labyrinth-boot-keeper's packaged files (LAB-136; the program is packages/tools/src/boot_keeper.rs, its tests are Rust): the
path unit on /.snapshots and its service, the hibernation guard, the generator, the pacman hook that writes a kernel's unified
kernel image preset before mkinitcpio's own hook, the one that holds every package transaction while a rollback waits for the
restart, and the tmpfiles.d line of the image folder; and the boot menu's two units (LAB-132, LAB-154): the one that hides
systemd-boot's menu for the next start once a start reaches the login screen, which labyrinth-install-bootfinish enables, and
the one in the start-up image that shows it again early in every start (labyrinth-system-files ships it beside the mkinitcpio
hook that puts it there, tests/test_boot_menu_hook.sh). All of them act only on a system that starts through systemd-boot
(/etc/kernel/cmdline), so a system on GRUB gets nothing new. Reads the files; the units are checked with systemd-analyze when
it is there. Run: python tests/test_boot_keeper.py"""

import fnmatch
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
# no package transaction while a rollback waits for the restart (labyrinth-boot-keeper hold)
HOLD = "00-labyrinth-rollback-hold.hook"
RECIPE = ROOT / "packages" / "pkgbuilds" / "labyrinth-tools" / "PKGBUILD"
KEEPER = ("labyrinth-boot-keeper.path", "labyrinth-boot-keeper.service")
GUARD = "labyrinth-boot-guard.service"
MENU = "labyrinth-boot-menu.service"
# the boot menu's early half, in the start-up image (the hook labyrinth-boot-menu adds it), and the variable it removes:
# systemd-boot's LoaderConfigTimeout, under the boot loader's vendor GUID. labyrinth-system-files ships it, beside the hook, in
# a folder of mkinitcpio's (SHIPPED), so that a new version of it builds the images again
EARLY = "labyrinth-boot-menu-initrd.service"
SHIPPED = "/usr/lib/initcpio/labyrinth/" + EARLY
TIMEOUT_VARIABLE = "/sys/firmware/efi/efivars/LoaderConfigTimeout-4a67b082-0a4c-41cf-b6c7-440b29bb8c4f"
# a snapshot entry's command line (boot::snapshot_line) and the system's own
SNAPSHOT_LINE = "root=UUID=1 rootflags=subvol=@/.snapshots/5/snapshot quiet ro systemd.volatile=overlay noresume"
SYSTEM_LINE = "root=UUID=1 rootflags=subvol=@ rw quiet resume=UUID=1 resume_offset=533760"


def lines(text):
    return [l.strip() for l in text.splitlines() if l.strip() and not l.strip().startswith("#")]


def unit_file(name):
    return ROOT / "profile" / "airootfs" / SHIPPED.lstrip("/") if name == EARLY else UNITS / name


def unit(name):
    return lines(unit_file(name).read_text(encoding="utf-8"))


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

    def test_a_start_that_reaches_the_login_screen_hides_the_menu_for_the_next_one(self):
        """loader.conf shows the menu for 2 s; this hides it with the persistent variable (LoaderConfigTimeout). Never the
        one-shot one: systemd-boot 262 shows the menu with no countdown whenever LoaderConfigTimeoutOneShot is set, so every
        start stopped at the menu. The start-up image removes the variable again early in each start (EARLY)."""
        menu = unit(MENU)
        for line in ("After=graphical.target", "WantedBy=graphical.target", "Type=oneshot",
                     "ExecStart=/usr/bin/bootctl set-timeout menu-hidden", "ConditionPathExists=/etc/kernel/cmdline",
                     "ConditionKernelCommandLine=!systemd.volatile=overlay"):
            self.assertIn(line, menu)
        self.assertEqual([l for l in menu if l.startswith("ExecStart")], ["ExecStart=/usr/bin/bootctl set-timeout menu-hidden"])
        for name in (MENU, EARLY):
            self.assertNotIn("oneshot", " ".join(l for l in unit(name) if l.startswith("Exec")), name)

    def test_early_in_every_start_the_image_shows_the_menu_again_for_the_next_one(self):
        """In the start-up image: the variable removed, so a start that never reaches the login screen leaves loader.conf's
        2 s menu for the next one. Only when the variable is there (no write after a start that did not set it), after the
        firmware's variables are mounted and after a resume from hibernation was tried (a resumed system already passed the
        login screen and keeps it hidden), before the image hands over to the system. It never stops or holds up a start:
        nothing requires it, it requires nothing, its failure is ignored, it waits for no device of its own, and its time is
        capped. In an older version from the menu it runs too (no command line condition), so the start after it shows the
        menu."""
        early = unit(EARLY)
        for line in ("DefaultDependencies=no", "ConditionPathExists=/etc/initrd-release",
                     f"ConditionPathExists={TIMEOUT_VARIABLE}", "Conflicts=shutdown.target", "Type=oneshot"):
            self.assertIn(line, early)
        after = " ".join(l.partition("=")[2] for l in early if l.startswith("After=")).split()
        self.assertEqual(sorted(after), ["sys-firmware-efi-efivars.mount", "systemd-hibernate-resume.service"])
        before = " ".join(l.partition("=")[2] for l in early if l.startswith("Before=")).split()
        self.assertEqual(sorted(before), ["initrd.target", "shutdown.target"])
        self.assertEqual([l for l in early if l.startswith("Exec")], ['ExecStart=-/usr/bin/bootctl set-timeout ""'])
        self.assertTrue(any(re.fullmatch(r"TimeoutSec=\d+s", l) for l in early), "its time is capped")
        for key in ("Requires", "Requisite", "BindsTo", "PartOf", "Upholds", "Wants", "OnFailure", "OnSuccess", "FailureAction",
                    "SuccessAction", "ConditionKernelCommandLine", "RequiresMountsFor", "WantsMountsFor", "WantedBy",
                    "RequiredBy", "StartLimitAction", "JobTimeoutAction"):
            self.assertFalse([l for l in early if l.startswith(key + "=")], key)
        self.assertNotIn("[Install]", early, "the hook links it into the image's initrd.target, nothing enables it")
        for name in os.listdir(UNITS):
            for l in unit(name):
                if re.match(r"(Requires|Requisite|BindsTo|RequiredBy|Upholds)=", l):
                    self.assertNotIn(EARLY, l, name)

    @unittest.skipUnless(shutil.which("systemd-analyze"), "systemd-analyze is not installed")
    def test_the_command_line_decides_which_of_them_runs(self):
        """Each unit's kernel command line conditions, evaluated by systemd with a snapshot entry's line and the system's own
        as the kernel's (SYSTEMD_PROC_CMDLINE). The path condition is left out: it is this computer's /etc."""
        for line, keeper, guard in ((SNAPSHOT_LINE, False, True), (SYSTEM_LINE, True, False)):
            for name, want in ((KEEPER[0], keeper), (KEEPER[1], keeper), (GUARD, guard), (MENU, keeper)):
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
            for name in (*KEEPER, GUARD, MENU, EARLY):
                r = subprocess.run(["systemd-analyze", "verify", "--man=no", str(unit_file(name))], capture_output=True, text=True,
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

    def test_no_package_transaction_runs_while_a_rollback_waits_for_the_restart(self):
        """Every transaction, before snap-pac's snapshot: the hook stops it while labyrinth-rollback's mark is in /run."""
        hook = (TOOLS / "hooks" / HOLD).read_text(encoding="utf-8")
        for line in ("Type = Package", "Operation = Install", "Operation = Upgrade", "Operation = Remove", "Target = *",
                     "When = PreTransaction", "Exec = /usr/bin/labyrinth-boot-keeper hold", "AbortOnFail"):
            self.assertIn("\n" + line + "\n", hook, line)
        self.assertLess(HOLD, "05-snap-pac-pre.hook")
        stock = Path("/usr/share/libalpm/hooks/05-snap-pac-pre.hook")
        if stock.exists():
            self.assertIn("When = PreTransaction", stock.read_text(encoding="utf-8"))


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
        for name in (*KEEPER, GUARD, MENU):
            self.assertIn(name, units.group(1).replace("\\\n", " ").split())
        self.assertNotIn(EARLY, units.group(1), "labyrinth-system-files ships it, beside the hook")
        self.assertFalse((UNITS / EARLY).exists(), "one copy only")
        for target, name in (("paths.target", KEEPER[0]), ("sysinit.target", GUARD)):
            self.assertIn(f'ln -s ../{name} "$pkgdir/usr/lib/systemd/system/{target}.wants/{name}"', self.recipe)
        self.assertNotIn(".wants/labyrinth-boot-keeper.service", self.recipe, "the path unit starts the service")
        self.assertNotIn(f".wants/{MENU}", self.recipe, "an install enables it, not the package")
        self.assertNotIn(f".wants/{EARLY}", self.recipe, "only the start-up image wants it (the hook labyrinth-boot-menu)")
        for hook in (HOOK, HOLD):
            self.assertIn(f'install -Dm644 "$_src/hooks/{hook}" "$pkgdir/usr/share/libalpm/hooks/{hook}"', self.recipe)

    def test_a_change_to_the_early_unit_builds_every_start_up_image_again(self):
        """Each start-up image carries a copy of the early unit, so a new version of it must make mkinitcpio build them again:
        labyrinth-system-files ships it with the hook that puts it there, under usr/lib/initcpio, which mkinitcpio's pacman hook
        watches. A unit in /usr/lib/systemd/system (labyrinth-tools) reached no image until a kernel or systemd update."""
        files = subprocess.run([str(ROOT / "scripts" / "system-files.sh")], check=True, capture_output=True,
                               text=True).stdout.split()
        for path in (SHIPPED, "/usr/lib/initcpio/install/labyrinth-boot-menu"):
            self.assertIn(path, files, "labyrinth-system-files ships it")
        targets = ["usr/lib/initcpio/*"]
        stock = Path("/usr/share/libalpm/hooks/90-mkinitcpio-install.hook")
        if stock.exists():
            targets = [l.partition("=")[2].strip() for l in stock.read_text(encoding="utf-8").splitlines()
                       if l.replace(" ", "").startswith("Target=")]
        # pacman matches a path target as fnmatch does without FNM_PATHNAME: '*' takes '/' too, as fnmatchcase's does
        self.assertTrue([t for t in targets if fnmatch.fnmatchcase(SHIPPED.lstrip("/"), t)], targets)

    def test_the_install_enables_the_boot_menu_s_unit(self):
        finish = (TOOLS / "src" / "bootfinish.rs").read_text(encoding="utf-8")
        services = re.search(r"pub const SERVICES: \[&str; \d+\] = \[(.*?)\];", finish, re.S)
        self.assertTrue(services, "bootfinish.rs' SERVICES")
        self.assertIn(f'"{MENU}"', services.group(1))
        self.assertNotIn(f'"{EARLY}"', services.group(1), "it runs in the start-up image, not enabled in the system")

    def test_the_image_folder_comes_back_at_a_start(self):
        files = subprocess.run([str(ROOT / "scripts" / "system-files.sh")], check=True, capture_output=True,
                               text=True).stdout.split()
        self.assertIn("/etc/tmpfiles.d/labyrinth-boot.conf", files, "labyrinth-system-files ships it")
        conf = ROOT / "profile" / "airootfs" / "etc" / "tmpfiles.d" / "labyrinth-boot.conf"
        self.assertEqual(lines(conf.read_text(encoding="utf-8")), ["d /var/lib/labyrinth/boot 0700 root root -"])
        self.assertIn('pub const IMAGES: &str = "/var/lib/labyrinth/boot";', (TOOLS / "src" / "boot.rs").read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()
