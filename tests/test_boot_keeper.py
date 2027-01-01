#!/usr/bin/env python3
"""labyrinth-boot-keeper's packaged files (LAB-136; the program is packages/tools/src/boot_keeper.rs, its tests are Rust): the
path unit on /.snapshots and its service, the program's link in snapper's plugin folder that starts the service too (LAB-169),
the comparison of /boot at each start and the look at systemd-boot's program before bootctl copies it (LAB-143), the unit that
takes the older versions out of the menu before a hibernation (LAB-185), the hibernation guard, the generator, the pacman hook that writes a kernel's preset before mkinitcpio's own hook, the one that removes the image of
a kernel that is gone, the one that signs systemd-boot and the memory tester, the one that holds every package transaction while a
rollback waits for the restart, the package's scriptlet, and the tmpfiles.d line of the image folder; and
the boot menu's two units (LAB-132, LAB-154), around loader.conf's hidden menu: the one in the start-up image
that sets systemd-boot's one-shot timeout to 2 s early in every start (labyrinth-system-files ships it beside the mkinitcpio
hook that puts it there, tests/test_boot_menu_hook.sh), and the one that removes it once a start reaches the login screen,
which labyrinth-install-bootfinish enables; nothing writes the persistent timeout, which every systemd-boot on the computer
reads. All of them act only on a system that starts through systemd-boot (/etc/kernel/cmdline), so a system on GRUB gets
nothing new. Reads the files; the units are checked with systemd-analyze when it is there.
Run: python tests/test_boot_keeper.py"""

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
# no kernel's update while /boot is not mounted (labyrinth-boot-keeper mounted)
MOUNTED = "00-labyrinth-boot-mounted.hook"
# the image of a kernel that is gone goes (labyrinth-boot-keeper removed)
REMOVED = "95-labyrinth-boot-removed.hook"
# systemd-boot and the memory tester are signed (labyrinth-boot-keeper programs)
PROGRAMS = "96-labyrinth-boot-programs.hook"
RECIPE = ROOT / "packages" / "pkgbuilds" / "labyrinth-tools" / "PKGBUILD"
SCRIPTLET = RECIPE.parent / "labyrinth-tools.install"
KEEPER = ("labyrinth-boot-keeper.path", "labyrinth-boot-keeper.service")
CHECK = "labyrinth-boot-check.service"
# before systemd's unit copies systemd-boot to the EFI partition
LOADER = "systemd-boot-update.service.d/10-labyrinth.conf"
# snapper (0.13.2: SnapperDefines.h, PluginsImpl.cc) runs every program in this folder whose name starts with a digit, before
# and after each change; the keeper's link there starts its service after a snapshot is made, changed or deleted
PLUGINS = "/usr/lib/snapper/plugins"
PLUGIN = PLUGINS + "/50-labyrinth-boot-keeper"
GUARD = "labyrinth-boot-guard.service"
MENU = "labyrinth-boot-menu.service"
# no older version in the menu while the system is hibernated
HIDE = "labyrinth-boot-menu-hide.service"
# systemd's services that write the memory to a disk
SLEEP = ("systemd-hibernate.service", "systemd-hybrid-sleep.service", "systemd-suspend-then-hibernate.service")
# the boot menu's early half, in the start-up image (the hook labyrinth-boot-menu adds it). labyrinth-system-files ships it,
# beside the hook, in a folder of mkinitcpio's (SHIPPED), so that a new version of it builds the images again
EARLY = "labyrinth-boot-menu-initrd.service"
SHIPPED = "/usr/lib/initcpio/labyrinth/" + EARLY
# what each half runs: systemd-boot's one-shot timeout (LoaderConfigTimeoutOneShot), set to 2 s early in every start and at the
# install (bootfinish.rs' MENU_ONCE), removed once a start reaches the login screen; the loader removes it too, when it reads it
EARLY_EXEC = "ExecStart=-/usr/bin/bootctl set-timeout-oneshot 2"
MENU_EXEC = 'ExecStart=/usr/bin/bootctl set-timeout-oneshot ""'
# the persistent timeout, `bootctl set-timeout` (LoaderConfigTimeout, under systemd-boot's vendor GUID): every systemd-boot on
# the computer reads it, the USB stick's too, so nothing of Labyrinth's may write it
PERSISTENT = re.compile(r"\bset-timeout\b(?!-oneshot)|LoaderConfigTimeout(?!OneShot)")
# a snapshot entry's command line (boot::snapshot_line) and the system's own
SNAPSHOT_LINE = "root=UUID=1 rootflags=subvol=@/.snapshots/5/snapshot quiet ro systemd.volatile=overlay noresume systemd.swap=no"
SYSTEM_LINE = "root=UUID=1 rootflags=subvol=@ rw quiet resume=UUID=1 resume_offset=533760"


def lines(text):
    return [l.strip() for l in text.splitlines() if l.strip() and not l.strip().startswith("#")]


def unit_file(name):
    return ROOT / "profile" / "airootfs" / SHIPPED.lstrip("/") if name == EARLY else UNITS / name


def unit(name):
    return lines(unit_file(name).read_text(encoding="utf-8"))


def code_files():
    """Labyrinth's code and settings under packages/, profile/ and scripts/: Rust, units, pacman and mkinitcpio hooks, drop-ins,
    package recipes and scripts (a file with a shell or Python first line); no documents, no build output."""
    suffixes = (".rs", ".service", ".timer", ".path", ".socket", ".target", ".hook", ".conf", ".sh", ".py", ".install", ".preset")
    for top in ("packages", "profile", "scripts"):
        for folder, folders, names in os.walk(ROOT / top):
            folders[:] = [f for f in folders if f not in ("target", ".git", "__pycache__", "node_modules")]
            for name in names:
                path = Path(folder) / name
                if path.is_symlink() or not path.is_file():
                    continue
                if path.suffix in suffixes or name == "PKGBUILD" or "initcpio" in path.parts:
                    yield path
                elif path.stat().st_size < 1 << 20:
                    with open(path, "rb") as f:
                        if re.match(rb"#!.*(sh|python)", f.readline()):
                            yield path


class TheUnits(unittest.TestCase):
    def test_the_keeper_follows_the_snapshots_outside_an_older_version(self):
        path, service = (unit(n) for n in KEEPER)
        self.assertIn("PathChanged=/.snapshots", path)
        self.assertIn("Unit=labyrinth-boot-keeper.service", path)
        self.assertIn("WantedBy=paths.target", path)
        self.assertIn("Type=oneshot", service)
        self.assertIn("ExecStart=/usr/bin/labyrinth-boot-keeper sync", service)
        self.assertIn("SuccessExitStatus=1", service, "a /boot that is damaged is no failed service")
        self.assertIn("RequiresMountsFor=/.snapshots", service)
        self.assertIn(f"After={CHECK}", service, "the check of a start makes the mark, and waits for no run")
        self.assertIn("WantsMountsFor=/boot", service, "a start that fails for /boot leaves the mark, and the path unit goes round")
        self.assertIn("StartLimitIntervalSec=0", service[:service.index("[Service]")], "as many starts as there are changes")
        mark = re.search(r'pub const CHANGED: &str = "([^"]+)";', (TOOLS / "src" / "boot_keeper.rs").read_text(encoding="utf-8")).group(1)
        self.assertIn(f"PathExists={mark}", path, "a change during a run brings another run")
        self.assertIn(f"ExecStartPre=-/usr/bin/rm -f {mark}", service, "gone before the keeper looks")
        for name, text in zip(KEEPER, (path, service)):
            self.assertIn("ConditionPathExists=/etc/kernel/cmdline", text, name + ": systemd-boot only")
            self.assertIn("ConditionKernelCommandLine=!systemd.volatile=overlay", text, name + ": never in an older version")

    def test_each_start_compares_boot_with_what_was_put_there(self):
        check = unit(CHECK)
        for line in ("Type=oneshot", "ExecStart=/usr/bin/labyrinth-boot-keeper check", "WantedBy=multi-user.target",
                     "RequiresMountsFor=/boot", "ConditionPathExists=/etc/kernel/cmdline",
                     "ConditionKernelCommandLine=!systemd.volatile=overlay"):
            self.assertIn(line, check)
        self.assertIn("SuccessExitStatus=1", check, "an image that could not be made is no failed service")
        # /boot and /etc would be read-only for it, or fsck.fat would find no device
        for key in ("ProtectSystem", "PrivateDevices", "DevicePolicy", "ReadOnlyPaths", "InaccessiblePaths", "DynamicUser", "User"):
            self.assertFalse([l for l in check if l.startswith(key + "=")], key)
        order = {k: " ".join(l.partition("=")[2] for l in check if l.startswith(k + "=")).split() for k in ("After", "Before")}
        # the look finds what is still wrong; and nobody else writes to /boot meanwhile
        self.assertIn("labyrinth-update-look.service", order["Before"])
        # the first start puts the keys into the firmware: after that only signed images start
        self.assertIn("yggdrasil-secure-boot-enroll.service", order["Before"])
        self.assertIn("labyrinth-kernel-modules.service", order["After"])
        for writes in ("systemd-boot-random-seed.service", "systemd-boot-update.service"):
            self.assertIn(writes, order["After"])

    def test_bootctl_copies_systemd_boot_only_when_the_keeper_says_yes(self):
        self.assertEqual(unit(LOADER), ["[Service]", "ExecCondition=/usr/bin/labyrinth-boot-keeper loader"])
        stock = Path("/usr/lib/systemd/system") / LOADER.partition(".d/")[0]
        if stock.exists():
            text = lines(stock.read_text(encoding="utf-8"))
            self.assertEqual([l for l in text if l.startswith("Exec")], ["ExecStart=bootctl --variables=no --graceful update"])
            self.assertIn("Type=oneshot", text)

    def test_the_guard_runs_in_an_older_version_before_the_local_file_systems(self):
        guard = unit(GUARD)
        for line in ("ConditionKernelCommandLine=systemd.volatile=overlay", "DefaultDependencies=no", "Wants=local-fs-pre.target",
                     "Conflicts=shutdown.target", "Type=oneshot", "ExecStart=/usr/bin/labyrinth-boot-keeper guard", "WantedBy=sysinit.target"):
            self.assertIn(line, guard)
        # labyrinth-grub-snapshots reads in a snapshot's own unit whether its guard runs on GRUB
        self.assertFalse([l for l in guard if l.startswith("ConditionPath")], "on GRUB too")
        before = " ".join(l.partition("=")[2] for l in guard if l.startswith("Before=")).split()
        # systemd-hibernate-clear.service removes the note in the firmware that the guard reads; plymouth's screen, started
        # after the guard's words, would cover them
        self.assertEqual(sorted(before), ["local-fs-pre.target", "plymouth-start.service", "shutdown.target",
                                          "systemd-hibernate-clear.service"])
        self.assertFalse([l for l in guard if l.startswith(("After=", "Requires=", "BindsTo="))], "it waits for nothing")

    def test_no_older_version_is_in_the_menu_while_the_system_is_hibernated(self):
        """The unit starts before each of systemd's services that write the memory to a disk, and stops once none of them runs,
        whether the system came back or could not hibernate. It can stop none of them, nor hold one up for long."""
        hide = unit(HIDE)
        for line in ("StopWhenUnneeded=yes", "Type=oneshot", "RemainAfterExit=yes", "ConditionPathIsMountPoint=/boot",
                     "ExecStart=/usr/bin/labyrinth-boot-keeper hide", "ExecStopPost=/usr/bin/labyrinth-boot-keeper show",
                     "ConditionPathExists=/etc/kernel/cmdline"):
            self.assertIn(line, hide)
        before = " ".join(l.partition("=")[2] for l in hide if l.startswith("Before=")).split()
        self.assertEqual(sorted(before), sorted(SLEEP))
        # it starts nothing else (RequiresMountsFor= would wait for the disk of a /boot that is gone), and its failure does nothing
        for key in ("Requires", "RequiresMountsFor", "WantsMountsFor", "Wants", "BindsTo", "After", "RequiredBy", "FailureAction",
                    "OnFailure"):
            self.assertFalse([l for l in hide if l.startswith(key + "=")], key)
        # /boot would be read-only for it, or fsck.fat would find no device
        for key in ("ProtectSystem", "PrivateDevices", "DevicePolicy", "ReadOnlyPaths", "InaccessiblePaths", "DynamicUser", "User"):
            self.assertFalse([l for l in hide if l.startswith(key + "=")], key)
        limits = {k: int(v) for k, _, v in (l.partition("=") for l in hide if l.startswith("Timeout"))}
        self.assertEqual(set(limits), {"TimeoutStartSec", "TimeoutStopSec"})
        self.assertLessEqual(sum(limits.values()), 45, "what a hibernation waits for it")

    def test_a_start_that_reaches_the_login_screen_hides_the_menu_for_the_next_one(self):
        """loader.conf hides the menu; the start-up image set the one-shot timeout early in this start (EARLY), and this
        removes it once the start reaches the login screen, so the next start hides the menu. LAB-132's unit set the one-shot
        to menu-hidden here instead: systemd-boot forces the menu whenever the one-shot is set, and with a timeout of 0 it
        waited for a key, so every start stopped at the menu."""
        menu = unit(MENU)
        for line in ("After=graphical.target", "WantedBy=graphical.target", "Type=oneshot", MENU_EXEC,
                     "ConditionPathExists=/etc/kernel/cmdline", "ConditionKernelCommandLine=!systemd.volatile=overlay"):
            self.assertIn(line, menu)
        self.assertEqual([l for l in menu if l.startswith("Exec")], [MENU_EXEC], "it removes the one-shot, nothing else")

    def test_early_in_every_start_the_image_shows_the_menu_again_for_the_next_one(self):
        """In the start-up image: the one-shot timeout set to 2 s, so a start that never reaches the login screen leaves it for
        the next one, which shows the menu for 2 s. In every start, whatever the firmware holds (systemd-boot removed any
        earlier one-shot when it read it at this start): no condition on a firmware variable. After the firmware's variables
        are mounted and after a resume from hibernation was tried (a resumed system never gets here, and writes nothing), before
        the image hands over to the system. It never stops or holds up a start: nothing requires it, it requires nothing, its
        failure is ignored, it waits for no device of its own, and its time is capped. In an older version from the menu it
        runs too (no command line condition), so the start after it shows the menu."""
        early = unit(EARLY)
        for line in ("DefaultDependencies=no", "ConditionPathExists=/etc/initrd-release", "Conflicts=shutdown.target",
                     "Type=oneshot"):
            self.assertIn(line, early)
        self.assertEqual([l for l in early if l.startswith("Condition")], ["ConditionPathExists=/etc/initrd-release"])
        after = " ".join(l.partition("=")[2] for l in early if l.startswith("After=")).split()
        self.assertEqual(sorted(after), ["sys-firmware-efi-efivars.mount", "systemd-hibernate-resume.service"])
        before = " ".join(l.partition("=")[2] for l in early if l.startswith("Before=")).split()
        self.assertEqual(sorted(before), ["initrd.target", "shutdown.target"])
        self.assertEqual([l for l in early if l.startswith("Exec")], [EARLY_EXEC])
        self.assertTrue(any(re.fullmatch(r"TimeoutSec=\d+s", l) for l in early), "its time is capped")
        for key in ("Requires", "Requisite", "BindsTo", "PartOf", "Upholds", "Wants", "OnFailure", "OnSuccess", "FailureAction",
                    "SuccessAction", "ConditionKernelCommandLine", "RequiresMountsFor", "WantsMountsFor", "WantedBy",
                    "RequiredBy", "StartLimitAction", "JobTimeoutAction"):
            self.assertFalse([l for l in early if l.startswith(key + "=")], key)
        self.assertNotIn("[Install]", early, "the hook links it into the image's initrd.target, nothing enables it")
        for name in (p.relative_to(UNITS) for p in UNITS.rglob("*") if p.is_file()):
            for l in unit(name):
                if re.match(r"(Requires|Requisite|BindsTo|RequiredBy|Upholds)=", l):
                    self.assertNotIn(EARLY, l, name)

    def test_nothing_writes_the_persistent_timeout(self):
        """Every systemd-boot on the computer reads the persistent LoaderConfigTimeout, the USB stick's too, whose menu (the
        entries with speech, its 15 s and its beep) it would hide: no unit, hook, drop-in, script or Rust program of Labyrinth's
        writes it (`bootctl set-timeout`, or its efivarfs file). Comments may name it."""
        found = []
        for path in code_files():
            for n, line in enumerate(path.read_text(encoding="utf-8", errors="replace").splitlines(), 1):
                if not line.lstrip().startswith(("#", "//")) and PERSISTENT.search(line):
                    found.append(f"{path.relative_to(ROOT)}:{n}: {line.strip()}")
        self.assertEqual(found, [])
        # the places that write the one-shot are among those read
        read = {p.relative_to(ROOT).as_posix() for p in code_files()}
        for path in (unit_file(MENU), unit_file(EARLY), ROOT / "profile/airootfs/usr/lib/initcpio/install/labyrinth-boot-menu",
                     ROOT / "profile/airootfs/etc/mkinitcpio.conf.d/labyrinth-boot-menu.conf", TOOLS / "src/bootfinish.rs",
                     TOOLS / "src/boot.rs"):
            self.assertIn(path.relative_to(ROOT).as_posix(), read)
        self.assertTrue(PERSISTENT.search("ExecStart=/usr/bin/bootctl set-timeout menu-hidden"), "the pattern finds a write")
        self.assertTrue(PERSISTENT.search('run(&["bootctl", "set-timeout", ""])'))
        self.assertFalse(PERSISTENT.search(EARLY_EXEC) or PERSISTENT.search(MENU_EXEC))

    @unittest.skipUnless(shutil.which("systemd-analyze"), "systemd-analyze is not installed")
    def test_the_command_line_decides_which_of_them_runs(self):
        """Each unit's kernel command line conditions, evaluated by systemd with a snapshot entry's line and the system's own
        as the kernel's (SYSTEMD_PROC_CMDLINE). The path condition is left out: it is this computer's /etc."""
        for line, keeper, guard in ((SNAPSHOT_LINE, False, True), (SYSTEM_LINE, True, False)):
            for name, want in ((KEEPER[0], keeper), (KEEPER[1], keeper), (GUARD, guard), (MENU, keeper), (HIDE, keeper)):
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
            for name in (*KEEPER, CHECK, GUARD, MENU, HIDE, EARLY):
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

    def test_the_image_of_a_kernel_that_is_gone_goes_after_the_others_are_made(self):
        hook = (TOOLS / "hooks" / REMOVED).read_text(encoding="utf-8")
        for line in ("Type = Path", "Operation = Install", "Operation = Upgrade", "Operation = Remove",
                     "Target = usr/lib/modules/*/vmlinuz", "When = PostTransaction", "Exec = /usr/bin/labyrinth-boot-keeper removed"):
            self.assertIn("\n" + line + "\n", hook, line)
        self.assertNotIn("AbortOnFail", hook)
        self.assertLess("90-mkinitcpio-install.hook", REMOVED)

    def test_systemd_boot_and_the_memory_tester_are_signed_before_sbctl_s_hook_signs_what_it_finds(self):
        hook = (TOOLS / "hooks" / PROGRAMS).read_text(encoding="utf-8")
        for line in ("Type = Path", "Operation = Install", "Operation = Upgrade", "Target = usr/lib/systemd/boot/efi/systemd-bootx64.efi",
                     "Target = boot/memtest86+/memtest86x64.efi", "When = PostTransaction",
                     "Exec = /usr/bin/labyrinth-boot-keeper programs"):
            self.assertIn("\n" + line + "\n", hook, line)
        # the memory tester's entry goes with its package
        self.assertIn("\n[Trigger]\nType = Path\nOperation = Remove\nTarget = boot/memtest86+/memtest86x64.efi\n", hook)
        self.assertNotIn("AbortOnFail", hook)
        self.assertLess(PROGRAMS, "zz-sbctl.hook")
        # the files that the program looks at
        for path, source in (("usr/lib/systemd/boot/efi/systemd-bootx64.efi", "boot.rs"),
                             ("boot/memtest86+/memtest86x64.efi", "bootfinish.rs")):
            self.assertIn(f'"/{path}"', (TOOLS / "src" / source).read_text(encoding="utf-8"))

    def test_no_kernel_s_update_runs_while_boot_is_not_mounted(self):
        """Before the hook that holds back a restart until a transaction's end: one that is stopped here has no end."""
        hook = (TOOLS / "hooks" / MOUNTED).read_text(encoding="utf-8")
        for line in ("Type = Path", "Operation = Install", "Operation = Upgrade", "Operation = Remove", "When = PreTransaction",
                     "Target = usr/lib/modules/*/vmlinuz", "AbortOnFail",
                     "Exec = /usr/bin/sh -c '/usr/bin/labyrinth-boot-keeper mounted; test $? != 75'"):
            self.assertIn("\n" + line + "\n", hook, line)
        self.assertLess(MOUNTED, "01-labyrinth-package-hold.hook")
        # pacman's own match (fnmatch): what a package has there, and not the folder, which `filesystem` has
        targets = re.findall(r"(?m)^Target = (.*)$", hook)
        for path, stops in (("boot/memtest86+/memtest86x64.efi", True), ("usr/lib/modules/7.4.0-6-cachyos/vmlinuz", True),
                            ("boot/", False), ("usr/lib/modules/7.4.0-6-cachyos/kernel/fs/fat/vfat.ko.zst", False), ("usr/bin/boot", False)):
            self.assertEqual(any(fnmatch.fnmatchcase(path, t) for t in targets), stops, path)

    def test_no_package_transaction_runs_while_a_rollback_waits_for_the_restart(self):
        """Every transaction, before the snapshot: the hook stops it while labyrinth-rollback's mark is in /run."""
        hook = (TOOLS / "hooks" / HOLD).read_text(encoding="utf-8")
        for line in ("Type = Package", "Operation = Install", "Operation = Upgrade", "Operation = Remove", "Target = *",
                     "When = PreTransaction", "AbortOnFail",
                     # 75 is the program's own; a program that does not run must not block the update that repairs it
                     "Exec = /usr/bin/sh -c '/usr/bin/labyrinth-boot-keeper hold; test $? != 75'"):
            self.assertIn("\n" + line + "\n", hook, line)
        self.assertLess(HOLD, "05-labyrinth-snapshot.hook")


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
        for name in (*KEEPER, CHECK, LOADER, GUARD, MENU, HIDE):
            self.assertIn(name, units.group(1).replace("\\\n", " ").split())
        self.assertNotIn(EARLY, units.group(1), "labyrinth-system-files ships it, beside the hook")
        self.assertFalse((UNITS / EARLY).exists(), "one copy only")
        for target, name in (("paths.target", KEEPER[0]), ("sysinit.target", GUARD), ("multi-user.target", CHECK)):
            self.assertIn(f'ln -s ../{name} "$pkgdir/usr/lib/systemd/system/{target}.wants/{name}"', self.recipe)
        self.assertNotIn(".wants/labyrinth-boot-keeper.service", self.recipe, "the path unit starts the service")
        self.assertNotIn(f".wants/{MENU}", self.recipe, "an install enables it, not the package")
        self.assertNotIn(f".wants/{EARLY}", self.recipe, "only the start-up image wants it (the hook labyrinth-boot-menu)")
        for hook in (HOOK, HOLD, MOUNTED, REMOVED, PROGRAMS):
            self.assertIn(f'install -Dm644 "$_src/hooks/{hook}" "$pkgdir/usr/share/libalpm/hooks/{hook}"', self.recipe)

    def test_it_brings_all_that_a_main_image_needs(self):
        """Without the scriptlet an update writes no preset, without dosfstools there is no file check of /boot and so nothing is
        written there, and without the stub no image can be made."""
        self.assertRegex(self.recipe, rf"(?m)^install={re.escape(SCRIPTLET.name)}$")
        needs = " ".join(re.findall(r"(?m)^\s*depends(?:\+)?=\(([^)]*)\)", self.recipe))
        for package in ("dosfstools", "labyrinth-boot-stub"):
            self.assertIn(f"'{package}'", needs)

    def test_the_scriptlet_changes_the_presets_and_changes_them_back_before_the_package_goes(self):
        """pacman runs its functions in the system's root folder. Whatever the keeper ends with, the package comes and goes."""
        for function, version, words in (("post_install", "1.1.0-1", ["preset"]), ("post_upgrade", "1.2.0-1", ["preset"]),
                                         ("pre_remove", "1.2.0-1", ["leave"])):
            for code in (0, 1):
                with tempfile.TemporaryDirectory() as root:
                    programs = Path(root) / "usr" / "bin"
                    programs.mkdir(parents=True)
                    for name in ("labyrinth-boot-keeper", "labyrinth-os-release", "labyrinth-bluetooth-privacy", "labyrinth-distress",
                                 "labyrinth-snapshot"):
                        (programs / name).write_text(f'#!/bin/sh\necho "{name} $*" >> "{root}/ran"\nexit {code}\n', encoding="utf-8")
                        (programs / name).chmod(0o755)
                    r = subprocess.run(["bash", "-c", f'. "{SCRIPTLET}"; sync() {{ :; }}; cd "{root}" && {function} {version}'],
                                       capture_output=True, text=True, timeout=60)
                    self.assertEqual((r.returncode, r.stderr), (0, ""), function)
                    ran = [l.partition(" ")[2] for l in (Path(root) / "ran").read_text(encoding="utf-8").splitlines()
                           if l.startswith("labyrinth-boot-keeper ")]
                    self.assertEqual(ran, words, function)

    def test_an_update_starts_the_path_unit_again_that_had_failed(self):
        """Only on a system that runs, and only when it had failed: one that a person has stopped stays as it is."""
        units = "labyrinth-boot-keeper.path labyrinth-boot-keeper.service"
        for live, failed, asked in ((True, True, [f"reset-failed {units}", f"--no-block start {units}"]), (True, False, []),
                                    (False, True, [])):
            for code in (0, 1):
                with tempfile.TemporaryDirectory() as root:
                    if live:
                        (Path(root) / "run" / "systemd" / "system").mkdir(parents=True)
                    stand_in = (f'systemctl() {{ case "$*" in *is-failed*) return {0 if failed else 1};; *is-active*) return 3;; esac; '
                                f'echo "$*" >> "{root}/ran"; return {code}; }}')
                    r = subprocess.run(["bash", "-c", f'. "{SCRIPTLET}"; sync() {{ :; }}; {stand_in}; cd "{root}" && post_upgrade 1.1.0-2'],
                                       capture_output=True, text=True, timeout=60)
                    self.assertEqual(r.returncode, 0, r.stderr)
                    ran = Path(root) / "ran"
                    self.assertEqual(ran.read_text(encoding="utf-8").splitlines() if ran.exists() else [], asked)

    def test_grub_s_menu_service_takes_up_what_comes_and_goes_with_the_package(self):
        """LAB-133: grub-btrfs' service runs labyrinth-grub-snapshots by a drop-in. Without a restart of the service the next snapshot would
        be in the menu the old way, and once the package is gone the service would keep its old menu for good. The restart can take the
        service before it has added the snapshot from before the update, so the menu is written once more."""
        for function in ("post_install", "post_upgrade", "post_remove"):
            for live, active in ((True, True), (True, False), (False, True)):
                for code in (0, 1):
                    with tempfile.TemporaryDirectory() as root:
                        if live:
                            (Path(root) / "run" / "systemd" / "system").mkdir(parents=True)
                        for name, text in (("etc/grub.d/41_snapshots-btrfs", f'echo "menu $GRUB_BTRFS_SCRIPT_CHECK" >> "{root}/ran"; echo x; echo x >&2'),
                                           ("usr/bin/labyrinth-grub-snapshots", ":")):
                            if function == "post_remove" and "labyrinth" in name:
                                continue
                            (Path(root) / name).parent.mkdir(parents=True)
                            (Path(root) / name).write_text(f"#!/bin/sh\n{text}\nexit {code}\n", encoding="utf-8")
                            (Path(root) / name).chmod(0o755)
                        menu = "menu " if function == "post_remove" else "menu labyrinth-grub-snapshots"
                        stand_in = (f'systemctl() {{ case "$*" in *is-failed*) return 1;; *is-active*) return {0 if active else 3};; esac; '
                                    f'echo "$*" >> "{root}/ran"; return {code}; }}')
                        r = subprocess.run(["bash", "-c", f'. "{SCRIPTLET}"; sync() {{ :; }}; {stand_in}; cd "{root}" && {function} 1.1.0-2'],
                                           capture_output=True, text=True, timeout=60)
                        self.assertEqual(r.returncode, 0, r.stderr)
                        ran = Path(root) / "ran"
                        self.assertEqual(ran.read_text(encoding="utf-8").splitlines() if ran.exists() else [],
                                         ["daemon-reload", "try-restart grub-btrfsd.service", menu] if live and active else [])
                        self.assertNotIn("x", r.stdout.split())

    def test_grub_btrfs_runs_our_program_over_its_menu(self):
        """The name of its check is one in /usr/bin (the script puts that folder before it), and a person's own in grub-btrfs' settings wins:
        its unit reads these by EnvironmentFile=, which goes over Environment=."""
        text = (TOOLS / "units" / "system" / "grub-btrfsd.service.d" / "10-labyrinth.conf").read_text(encoding="utf-8")
        self.assertEqual([l for l in text.splitlines() if l and not l.startswith("#")],
                         ["[Service]", "Environment=GRUB_BTRFS_SCRIPT_CHECK=labyrinth-grub-snapshots"])
        for script in ("42_labyrinth-snapshots", "43_labyrinth-start-once"):
            self.assertIn(f' install -Dm755 "$_src/grub.d/{script}" "$pkgdir/etc/grub.d/{script}"', self.recipe)

    def test_grub_mkconfig_s_script_is_a_file_of_its_own_that_always_ends_well(self):
        """LAB-133: as a link, `chmod -x` on it (GRUB's way to switch a script off) took the program from grub-btrfs' service, whose menu
        then never changed again. Another end than 0 would leave the computer without a new grub.cfg, and its output is a part of that:
        43's is meant to be (the choice of labyrinth-start-once), 42's is not."""
        for name, program, word, rest, said in (
                ("42_labyrinth-snapshots", "/usr/bin/labyrinth-grub-snapshots", "--menu", " >/dev/null || :", ""),
                ("43_labyrinth-start-once", "/usr/bin/labyrinth-start-once", "--grub", " || :", "menu\n")):
            with self.subTest(name):
                self.one_script_of_grub_mkconfig(TOOLS / "grub.d" / name, program, word, rest, said)

    def one_script_of_grub_mkconfig(self, script, program, word, rest, said):
        self.assertTrue(script.is_file() and not script.is_symlink() and os.access(script, os.X_OK))
        text = script.read_text(encoding="utf-8")
        self.assertEqual([l for l in text.splitlines() if not l.startswith("#")], [f"{program} {word}{rest}"])
        with tempfile.TemporaryDirectory() as d:
            for code in (0, 1, None):
                stand_in = Path(d) / "program"
                stand_in.unlink(missing_ok=True)
                if code is not None:
                    stand_in.write_text(f'#!/bin/sh\necho "$@" > "{d}/asked"\necho menu\nexit {code}\n', encoding="utf-8")
                    stand_in.chmod(0o755)
                r = subprocess.run(["sh", "-e", "-c", text.replace(program, str(stand_in))], capture_output=True, text=True, timeout=60)
                self.assertEqual((r.returncode, r.stdout), (0, "" if code is None else said))
                self.assertEqual((Path(d) / "asked").read_text(encoding="utf-8"), f"{word}\n")

    def test_snapper_starts_the_keeper_through_its_link_in_the_plugin_folder(self):
        """Deleting the newest snapshot changes no entry of /.snapshots (snapper keeps its folder, UNIQUE_NUMBERS), so the path
        unit never sees it (the 2026-12-18 VM run): snapper's plugin folder holds the keeper, which under that name starts its
        service after every snapshot made, changed or deleted (boot_keeper.rs' PLUGIN and `plugin`, whose Rust tests check
        the calls). The recipe's package() is run into a folder here, with stand-ins for the built programs: the link is in
        the package and leads to the installed program."""
        name = PLUGIN.rpartition("/")[2]
        self.assertTrue(name[:1].isdigit(), "snapper runs only the names that start with a digit")
        self.assertIn(f'pub const PLUGIN: &str = "{PLUGIN}";', (TOOLS / "src" / "boot_keeper.rs").read_text(encoding="utf-8"))
        bins = re.findall(r'^\[\[bin\]\]\nname = "([^"]+)"', (TOOLS / "Cargo.toml").read_text(encoding="utf-8"), re.M)
        self.assertIn("labyrinth-boot-keeper", bins)
        package = re.search(r"^package\(\) \{\n.*?^\}\n", self.recipe, re.M | re.S)
        self.assertTrue(package, "the recipe's package()")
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
            link = pkg / PLUGIN.lstrip("/")
            self.assertTrue(link.is_symlink(), "a link, so the plugin is always the installed program")
            self.assertFalse(os.path.isabs(os.readlink(link)), "relative, as the package's other links")
            self.assertEqual(link.resolve(), (pkg / "usr" / "bin" / "labyrinth-boot-keeper").resolve())
            self.assertEqual(link.read_text(encoding="utf-8"), "labyrinth-boot-keeper")
            self.assertEqual(sorted(p.name for p in (pkg / PLUGINS.lstrip("/")).iterdir()), [name], "nothing else for snapper")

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

    def test_the_install_sets_the_one_shot_for_the_first_start(self):
        """labyrinth-install-bootfinish sets the one-shot timeout as the early unit does, once, so the first start shows the menu
        for 2 s although loader.conf hides it (docs/FIRST_BOOT.md); its Rust test checks the command it runs."""
        finish = (TOOLS / "src" / "bootfinish.rs").read_text(encoding="utf-8")
        once = re.search(r'pub const MENU_ONCE: \[&str; 3\] = \[(.*?)\];', finish)
        self.assertTrue(once, "bootfinish.rs' MENU_ONCE")
        argv = re.findall(r'"([^"]*)"', once.group(1))
        self.assertEqual(["/usr/bin/" + argv[0], *argv[1:]], EARLY_EXEC.partition("=-")[2].split(), "the early unit's command")
        main = finish[finish.index("fn finish() -> i32"):finish.index("#[cfg(test)]")]
        self.assertEqual(main.count("menu_at_first_start("), 1, "the install sets it once")
        self.assertLess(main.index("menu(\"/\")"), main.index("menu_at_first_start("), "after loader.conf is written")
        self.assertIn("timeout menu-hidden", (TOOLS / "src" / "boot.rs").read_text(encoding="utf-8"), "loader.conf hides the menu")

    def test_the_image_folder_comes_back_at_a_start(self):
        files = subprocess.run([str(ROOT / "scripts" / "system-files.sh")], check=True, capture_output=True,
                               text=True).stdout.split()
        self.assertIn("/etc/tmpfiles.d/labyrinth-boot.conf", files, "labyrinth-system-files ships it")
        conf = ROOT / "profile" / "airootfs" / "etc" / "tmpfiles.d" / "labyrinth-boot.conf"
        self.assertEqual(lines(conf.read_text(encoding="utf-8")), ["d /var/lib/labyrinth/boot 0700 root root -"])
        self.assertIn('pub const IMAGES: &str = "/var/lib/labyrinth/boot";', (TOOLS / "src" / "boot.rs").read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()
