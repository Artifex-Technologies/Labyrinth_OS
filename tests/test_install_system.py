"""Tests for Labyrinth's side of the installer: its integration file (labyrinth-installer.conf), the browser and optional-part
lists, and labyrinth-first-components. The install program itself is Yggdrasil's yggdrasil-install-system (since 2026-11-07;
its own tests are in Yggdrasil's packages/install-system). What it does with Labyrinth's lists and settings, TheInstallProgram
checks by running that program's tests for an OS's own files on Labyrinth's (a cargo build in a Yggdrasil checkout next to
this repository, or YGGDRASIL_DIR, so only when asked: LABYRINTH_INSTALL_PROGRAM_TEST=1); the other tests read Labyrinth's
files. python tests/test_install_system.py"""
import json
import os
import re
import shlex
import shutil
import subprocess
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
AIROOTFS = os.path.join(ROOT, "profile", "airootfs")
CONF = os.path.join(AIROOTFS, "usr", "share", "yggdrasil", "integrations", "labyrinth-installer.conf")
YGG = os.environ.get("YGGDRASIL_DIR") or os.path.join(os.path.dirname(ROOT), "Yggdrasil")
# labyrinth-tools' Rust program (the image runs /usr/bin/labyrinth-first-components)
FIRST = os.path.join(ROOT, "packages", "tools", "src", "first_components.rs")
# the install program and its tests for an OS's own files (Yggdrasil d4486b6, the merge of the systemd-boot install)
INSTALL_PROGRAM = os.path.join(YGG, "packages", "install-system")


def conf_values(path=CONF):
    values = {}
    for line in open(path).read().splitlines():
        line = line.split("#", 1)[0].strip()
        if "=" in line:
            k, v = line.split("=", 1)
            values[k.strip()] = v.strip()
    return values


class TheIntegrationFile(unittest.TestCase):
    def test_it_names_yggdrasils_program_and_labyrinths_own_steps(self):
        c = conf_values()
        self.assertEqual(c["kind"], "installer")
        self.assertEqual(c["command"], "/usr/bin/yggdrasil-install-system")
        # Labyrinth's own steps come with the labyrinth-tools package (/usr/bin), which the image installs
        pkgbuild = open(os.path.join(ROOT, "packages", "pkgbuilds", "labyrinth-tools", "PKGBUILD")).read()
        for key in ("cleanup", "finish"):
            name = os.path.basename(c[key])
            self.assertEqual(c[key], "/usr/bin/" + name, key)
            self.assertRegex(pkgbuild, r"\b%s\b" % re.escape(name), f"{key}: labyrinth-tools installs {name}")
        # the system starts through systemd-boot and unified kernel images (LAB-132; Yggdrasil's INSTALLER.md, "On systemd-boot")
        self.assertEqual(c["boot_loader"], "systemd-boot")
        # LAB-273: what the snapshots of / have to hold gets no partition of its own
        self.assertEqual(c["on_root"].split(), ["/var", "/opt"])
        for key in ("browsers", "extras", "components"):
            self.assertTrue(os.path.isfile(AIROOTFS + c[key]), f"{key}: {c[key]} is on the medium")
        self.assertIn("nvidia_drm.modeset=1", c["kernel_options"].split())
        # linux-cachyos does not lock the kernel down under Secure Boot (YGG-296), so no lockdown= word (lsm=...,lockdown,... is
        # the list of security modules, a different word); the Secure Boot switch has its own tests below
        self.assertEqual([w for w in c["kernel_options"].split() if w.startswith("lockdown=")], [], "no lockdown= word")
        # LAB-164: splash is the boot screen's own (Settings > Appearance > Boot screen writes it into
        # /etc/cmdline.d/yggdrasil-bootscreen.conf, YGG-453). mkinitcpio's drop-ins only add words, so with splash in
        # kernel_options (the installer's /etc/kernel/cmdline) the boot screen could never decide the images' command line
        self.assertNotIn("splash", c["kernel_options"].split())
        # LAB-180: nothing from beside a signed image: no credentials passed in at the start, no partition used for its type
        # (systemd reads the words in the start-up image and in the system, so none needs its rd. form)
        for word in ("systemd.import_credentials=no", "systemd.imds=no", "systemd.gpt_auto=no"):
            self.assertIn(word, c["kernel_options"].split())
        self.assertEqual(set(c["reserved_logins"].split()), {"heimdall", "sarina"})
        # the window fetches the install's downloads beforehand while the choices are made (Yggdrasil's INSTALLER.md)
        self.assertEqual(c["prefetch"], "yes")
        # and checks the medium while they are made (LAB-66): BFQ on the live medium for the idle I/O class, live only
        self.assertEqual(c["check_medium"], "yes")
        rule = os.path.join(AIROOTFS, "etc", "udev", "rules.d", "65-labyrinth-live-bfq.rules")
        text = open(rule).read()
        for match in ('ENV{ID_BUS}=="usb"', 'KERNEL=="mmcblk[0-9]*"', 'KERNEL=="sr[0-9]*"'):
            self.assertIn(match + ', ATTR{queue/scheduler}="bfq"', text)
        cleanup = open(os.path.join(ROOT, "packages", "tools", "src", "install_cleanup.rs")).read()
        self.assertIn('"/etc/udev/rules.d/65-labyrinth-live-bfq.rules"', cleanup)

    def test_the_image_carries_no_secure_boot_keys_and_no_sbctl_setup(self):
        # YGG-296: the install makes each computer's own keys and refuses an image that brings any (or configures sbctl itself).
        # Not /var/lib/sbctl alone: sbctl's pacman hook creates that folder, empty, in every image. This is what profile/airootfs
        # holds; the built image is checked in the VM run (docs/RELEASE_CHECKS.md: no /var/lib/sbctl/keys, no /etc/sbctl/sbctl.conf,
        # no /usr/share/secureboot on the live system before the install)
        for rel in ("var/lib/sbctl/keys", "etc/sbctl/sbctl.conf", "usr/share/secureboot"):
            self.assertFalse(os.path.lexists(os.path.join(AIROOTFS, rel)), rel + " is not in the image")
        packages = open(os.path.join(ROOT, "profile", "packages.base")).read().split()
        self.assertIn("sbctl", packages)

    def test_the_secure_boot_switch_is_on(self):
        # YGG-509: one line, and exactly the `yes` that Yggdrasil's tests/secure_boot.rs installs with
        # (on_systemd_boot_the_os_s_one_line_decides_it: with yes everything; nothing set up, nothing said, no key otherwise)
        with open(CONF, encoding="utf-8") as f:
            self.assertEqual([l for l in f if re.match(r"\s*secure_boot\b", l)], ["secure_boot = yes\n"])

    def test_the_first_login_list_is_where_labyrinth_first_components_reads_it(self):
        first = open(FIRST).read()
        self.assertIn(conf_values()["first_login"], first)
        # its units start only while the list is there and holds something (the user can empty it, not remove it)
        for unit in ("user/labyrinth-first-components.service", "system/labyrinth-first-install.service"):
            with open(os.path.join(ROOT, "packages", "tools", "units", unit)) as f:
                self.assertIn("ConditionFileNotEmpty=" + conf_values()["first_login"] + "\n", f.read())

    def test_the_installed_system_offers_the_same_device_list(self):
        # the installer integration is removed from the installed system (labyrinth-install-cleanup); the packages one stays and
        # names the same files for Yggdrasil's device offers
        packages = conf_values(os.path.join(AIROOTFS, "usr", "share", "yggdrasil", "integrations", "labyrinth-packages.conf"))
        c = conf_values()
        self.assertEqual(packages["devices"], c["extras"])
        self.assertEqual(packages["first_login"], c["first_login"])
        self.assertEqual(packages["components"], c["components"])
        # Agora's list of installed apps leaves out what every install has (LAB-243)
        self.assertEqual(packages["base"], c["base_packages"])

    def test_the_install_program_finds_labyrinths_medium_and_names_it(self):
        """What the install program takes from this file and os-release (its test an_os_s_settings_make_its_install, run by
        TheInstallProgram) meets the rest of Labyrinth: the system image under archiso's place for os-release's ID, which is
        profiledef.sh's install_dir; the encrypted system opened as ID-root, the name labyrinth-rescue looks for; the boot
        menu named Labyrinth; and the group Razer's software needs given to the new account."""
        c = conf_values()
        release = conf_values(os.path.join(AIROOTFS, "etc", "os-release"))
        with open(os.path.join(ROOT, "profile", "profiledef.sh"), encoding="utf-8") as f:
            install_dir = re.search(r'(?m)^install_dir="([^"]+)"$', f.read()).group(1)
        self.assertNotIn("medium", c, "the image is found where archiso puts it")
        self.assertEqual(release["ID"], install_dir)
        with open(os.path.join(ROOT, "packages", "tools", "src", "rescue.rs"), encoding="utf-8") as f:
            self.assertIn(f'pub const MAPPER: &str = "{release["ID"]}-root";', f.read())
        self.assertEqual(c["name"], "Labyrinth")
        self.assertIn("openrazer", c["groups"].split())

    def test_usb_wifi_adapters_have_their_firmware_on_the_medium(self):
        # the installer's Network step joins Wi-Fi on the live medium, and the installed system is a copy of it: the firmware
        # the in-kernel drivers of common USB adapters load (mt76: MediaTek; rtw88 and rtl8xxxu: Realtek; ath9k_htc: Atheros)
        # comes with linux-firmware (all its parts) or must be named part by part
        with open(os.path.join(ROOT, "profile", "packages.x86_64"), encoding="utf-8") as f:
            iso = set(f.read().split())
        parts = {"linux-firmware-mediatek", "linux-firmware-realtek", "linux-firmware-atheros"}
        self.assertTrue("linux-firmware" in iso or parts <= iso, parts - iso)
        self.assertFalse({p for p in iso if "dkms" in p}, "no driver built on the machine on the medium")


CATALOG = os.path.join(AIROOTFS, "usr", "share", "labyrinth", "installer-browsers.json")
EXTRAS = os.path.join(AIROOTFS, "usr", "share", "labyrinth", "installer-extras.json")
COMPONENTS = os.path.join(AIROOTFS, "usr", "share", "labyrinth", "components.json")
# what the install program's tests read from the system image besides the lists the integration file names
IMAGE_FILES = ("/etc/os-release", "/etc/sysusers.d", "/etc/xdg/mimeapps.list", "/etc/yggdrasil/dock")


@unittest.skipUnless(os.environ.get("LABYRINTH_INSTALL_PROGRAM_TEST") == "1", "builds Yggdrasil's install program: LABYRINTH_INSTALL_PROGRAM_TEST=1")
class TheInstallProgram(unittest.TestCase):
    """Yggdrasil's install program (Rust) with Labyrinth's files: each test runs one of its tests for an OS's own files
    (Yggdrasil's packages/install-system/tests/install.rs, README "Tests") with YGGDRASIL_INSTALL_OS_CONF set to
    labyrinth-installer.conf and YGGDRASIL_INSTALL_OS_ROOT to a temporary image root holding Labyrinth's lists and image
    files where the installed medium has them (the base list where labyrinth-system-files puts it). Nothing outside the
    temporary folders is read or written: the installs run on the test's made-up computer. CI's rust job and
    release-check.sh without quick."""

    def run_rust_test(self, name):
        with open(os.path.join(INSTALL_PROGRAM, "tests", "install.rs"), encoding="utf-8") as f:
            self.assertIn(f"fn {name}()", f.read(), f"Yggdrasil at {YGG} predates the test (d4486b6 or later)")
        c = conf_values()
        with tempfile.TemporaryDirectory() as root:
            files = [(AIROOTFS + c[k], c[k]) for k in ("browsers", "extras", "components")]
            files += [(os.path.join(ROOT, "profile", "packages.base"), c["base_packages"])]
            files += [(AIROOTFS + p, p) for p in IMAGE_FILES]
            for src, dest in files:
                os.makedirs(os.path.dirname(root + dest), exist_ok=True)
                (shutil.copytree if os.path.isdir(src) else shutil.copy)(src, root + dest)
            env = dict(os.environ, YGGDRASIL_INSTALL_OS_CONF=CONF, YGGDRASIL_INSTALL_OS_ROOT=root)
            env.setdefault("CARGO_BUILD_JOBS", "4")

            def run(env):
                return subprocess.run(["cargo", "test", "--quiet", "--test", "install", name, "--", "--exact"],
                                      cwd=INSTALL_PROGRAM, env=env, capture_output=True, text=True)

            # the test passes at once without its two variables: with the files not where it is told, it must fail
            missing = run(dict(env, YGGDRASIL_INSTALL_OS_ROOT=os.path.join(root, "nowhere")))
            self.assertNotEqual(missing.returncode, 0, missing.stdout + missing.stderr)
            r = run(env)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("1 passed", r.stdout)

    def test_a_part_left_off_never_takes_a_base_package(self):
        """LAB-92: every part left off with all of their packages installed, the install removes the parts' own packages
        and no package of the base list (base_packages)."""
        self.run_rust_test("an_os_s_own_lists_never_take_its_base_system")

    def test_labyrinths_settings_make_its_install(self):
        """Name, system image, target and encrypted system's name from labyrinth-installer.conf and os-release; Heimdall's,
        Sarina's and the live medium's accounts refused for the new account; an encrypted install on systemd-boot starts every
        image's command line with kernel_options, opens the disk by that name from /etc/crypttab, writes the menu's settings
        and gives the new account the groups."""
        self.run_rust_test("an_os_s_settings_make_its_install")

    def test_the_browsers_are_offered_and_chosen_as_listed(self):
        """Every browser on installer-browsers.json read; choosing some removes the others and installs their own; the plan
        names known browsers only; each one chosen opens web links (Labyrinth's mimeapps.list) and takes the browser's place
        in Labyrinth's dock."""
        self.run_rust_test("an_os_s_browsers_are_offered_and_chosen_as_listed")

    def test_the_optional_parts_are_offered_and_planned_as_listed(self):
        """Every part and component read; on the medium kept or removed, otherwise left for the first login; a part left
        off never takes what a chosen one needs (LAB-80: eSpeak NG with Sarina ticked and the screen reader not) or the base
        system has; the plan names known parts only; the first-login list written."""
        self.run_rust_test("an_os_s_optional_parts_are_offered_and_planned_as_listed")


class Browsers(unittest.TestCase):
    """Labyrinth's browser list; what the install program does with it: TheInstallProgram."""

    def test_the_offered_browsers_are_the_linux_ones(self):
        with open(CATALOG, encoding="utf-8") as f:
            cat = json.load(f)["browsers"]
        self.assertEqual([b["id"] for b in cat], ["vivaldi", "firefox", "brave", "librewolf", "mullvad-browser", "waterfox"])
        self.assertEqual([b["id"] for b in cat if b.get("chosen")], ["vivaldi"], "Vivaldi is chosen to start with")
        for b in cat:
            self.assertTrue(b.get("packages"), b["id"])
            self.assertTrue(b.get("desktop"), b["id"])
            self.assertNotIn("flatpak", b, "no browser on the list comes from Flathub")


class Extras(unittest.TestCase):
    """Labyrinth's optional parts; what the install program does with them: TheInstallProgram."""

    def setUp(self):
        with open(EXTRAS, encoding="utf-8") as f:
            self.cat = json.load(f)["extras"]
        with open(COMPONENTS, encoding="utf-8") as f:
            self.comps = {c["id"]: c for c in json.load(f)["components"]}

    def test_sarina_and_heimdall_are_offered_as_components(self):
        ai = [e for e in self.cat if e.get("group") == "AI and security"]
        self.assertEqual([e["id"] for e in ai], ["sarina", "heimdall"])
        for e in self.cat:
            self.assertTrue(e["components"] and all(c in self.comps for c in e["components"]), e["id"])
            self.assertFalse(e.get("chosen"), "never chosen outright: only when the medium carries it or the device is plugged in")
        for e in ai:
            self.assertTrue(e.get("chosen_if_exists", "").startswith("/usr/bin/"), e["id"])

    def test_device_software_is_offered_only_online_and_ticked_by_the_device(self):
        devices = [e for e in self.cat if e.get("group") == "Devices"]
        self.assertTrue({"logitech", "gaming-mice", "razer", "xbox-controllers", "hp-printers"} <= {e["id"] for e in devices})
        for e in devices:
            ids = e.get("chosen_if_usb") or []
            self.assertTrue(ids and all(re.fullmatch(r"[0-9a-f]{4}(:[0-9a-f]{4})?", v) for v in ids), e["id"])
            self.assertEqual(len(ids), len(set(ids)), e["id"])
            self.assertNotIn("chosen_if_exists", e, "device software is never on the medium")
        # a maker's id counts only for its kind of device where the maker makes other things too (Yggdrasil's device_offers)
        kinds = {e["id"]: e.get("usb_kind") for e in devices}
        self.assertEqual(kinds, {"logitech": "input", "gaming-mice": "mouse", "razer": None, "ckb-next": "input",
                                 "xbox-controllers": "gamepad", "xbox-wireless-adapter": None, "hp-printers": "printer", "firmware-updates": None},
                         "a Corsair fan controller is no keyboard, a HyperX mouse (HP's id) no printer, a webcam no mouse")
        mice = next(e for e in devices if e["id"] == "gaming-mice")["chosen_if_usb"]
        self.assertTrue({"046d", "1038", "1e7d", "0b05", "258a:0036"} <= set(mice), "libratbag's makers")
        # nothing of it is on the medium, so choosing it queues it for the first login (online)
        razer = self.comps["razer"]["packages"]
        built = {"dkms", "linux-cachyos-headers", "linux-cachyos-lts-headers"}
        self.assertTrue(built <= set(razer), "a driver built on the machine brings what it needs")
        # LAB-240: by the adapter itself, all four that xone knows: a controller or another thing of Microsoft's does not need it
        stick = next(e for e in devices if e["id"] == "xbox-wireless-adapter")
        self.assertEqual(stick["chosen_if_usb"], ["045e:02e6", "045e:02f9", "045e:02fe", "045e:091e"])
        xone = self.comps["xbox-wireless-adapter"]
        self.assertTrue(built | {"xone-dkms", "xone-dongle-firmware"} <= set(xone["packages"]))
        self.assertTrue(xone["proprietary"] and "not free software" in stick["note"], "it says that the firmware is Microsoft's")

    def test_laptop_software_is_online_and_ticked_by_the_hardware(self):
        laptop = {e["id"]: e for e in self.cat if e.get("group") == "This laptop"}
        # the fingerprint reader comes and goes with Secure Boot's switch: the next test
        self.assertEqual(set(laptop) - {"fingerprint"}, {"thermald", "on-screen-keyboard"})
        with open(os.path.join(ROOT, "profile", "packages.x86_64"), encoding="utf-8") as f:
            iso = set(f.read().split())
        for e in laptop.values():
            self.assertNotIn("chosen_if_exists", e, "laptop software is never on the medium")
            for c in e["components"]:
                self.assertFalse(set(self.comps[c].get("packages", []) + self.comps[c].get("aur", [])) & iso, c)
        self.assertEqual(laptop["thermald"]["chosen_if_machine"],
                         {"cpu_vendor": "GenuineIntel", "battery": True, "absent": "/sys/devices/platform/thinkpad_acpi/dytc_lapmode"},
                         "Intel laptops, except ThinkPads whose firmware runs the cooling (thermald stops there by design)")
        self.assertEqual(self.comps["thermald"]["enable_system"], ["thermald.service"])
        self.assertEqual(laptop["on-screen-keyboard"]["chosen_if_machine"], {"tablet_switch": True})
        self.assertEqual(self.comps["on-screen-keyboard"]["aur"], ["wvkbd"])

    def test_the_fingerprint_reader_is_offered_exactly_while_secure_boot_is_set_up(self):
        # LAB-182: Settings adds a finger only with Secure Boot on, which no install has while the installer's switch says no
        offered = [e for e in self.cat if "fingerprint" in e["components"]]
        self.assertEqual(len(offered), 1 if conf_values()["secure_boot"] == "yes" else 0,
                         "the installer offers the Fingerprint reader exactly while secure_boot in labyrinth-installer.conf is yes. "
                         "With yes, put its entry back in installer-extras.json, under This laptop (git show 009a562:"
                         "profile/airootfs/usr/share/labyrinth/installer-extras.json has it; bring its chosen_if_usb up to the "
                         "readers libfprint supports now), and say so in docs/FIRST_BOOT.md, COMPONENTS.md, HARDWARE.md and "
                         "INSTALLER.md. With no, take the entry out")
        for e in offered:
            # by exact device: Synaptics (06cb) and Goodix (27c6) also make readers libfprint cannot drive
            fp = e["chosen_if_usb"]
            self.assertTrue(all(re.fullmatch(r"[0-9a-f]{4}:[0-9a-f]{4}", v) for v in fp), "vendor:product, lowercase hex")
            self.assertEqual(len(fp), len(set(fp)))
            self.assertIn("06cb:00fc", fp)
            self.assertNotIn("06cb:00a2", fp, "a Synaptics reader on libfprint's unsupported list")
            # a finger is taken only with both (Yggdrasil's yggdrasil_conf::needs has the words: any other hides the entry everywhere)
            self.assertEqual(e["needs"], ["secure-boot", "encryption"])
        # Agora has it either way, and says so while it cannot be used: it must not send anyone to switch Secure Boot on in the
        # firmware, where a system the installer did not set up for it would not start
        with open(os.path.join(AIROOTFS, "usr", "share", "labyrinth", "agora", "catalog.json"), encoding="utf-8") as f:
            agora = {a["id"]: a for a in json.load(f)["apps"]}["fingerprint"]
        self.assertEqual(agora["source"], {"type": "component", "id": "fingerprint"})
        for text in (agora["description"], self.comps["fingerprint"]["description"]):
            self.assertEqual("on new installs the reader cannot be used yet" in text, not offered, text)
        self.assertFalse(self.comps["fingerprint"].get("enable_system") or self.comps["fingerprint"].get("after_install"),
                         "installing fprintd changes nothing in PAM: fingerprint sign-in is the owner's switch in Settings")

    def test_sarina_shares_espeak_ng_with_the_screen_reader(self):
        """LAB-80: eSpeak NG is the screen reader's voice and gives Sarina's spoken replies their phonemes (sarina-git's
        optional dependency), so both parts list it, and both are on the everything medium. That the install, with the screen
        reader unticked and Sarina ticked, removes Orca and the rest but keeps it, is the install program's rule for a package
        a chosen part needs (TheInstallProgram's optional parts)."""
        with open(os.path.join(ROOT, "profile", "packages.x86_64"), encoding="utf-8") as f:
            medium = set(f.read().split())
        reader = set(self.comps["accessibility"]["packages"])
        self.assertIn("espeak-ng", reader)
        self.assertIn("espeak-ng", self.comps["sarina"]["packages"])
        self.assertTrue(reader | {"sarina-git"} <= medium, "both on the everything medium")


class FirmwareUpdates(unittest.TestCase):
    """fwupd (LAB-17): a component from Arch's repositories, never on the medium, offered under Devices and ticked by the
    hardware that gets firmware from LVFS. Reads the JSON files only, so it runs without a Yggdrasil checkout."""

    def setUp(self):
        with open(EXTRAS, encoding="utf-8") as f:
            self.extras = json.load(f)["extras"]
        with open(COMPONENTS, encoding="utf-8") as f:
            self.comps = json.load(f)
        self.entry = next(e for e in self.extras if e["id"] == "firmware-updates")
        self.comp = next(c for c in self.comps["components"] if c["id"] == "firmware-updates")

    def test_the_component_is_fwupd_from_arch_and_shares_nothing(self):
        c = self.comp
        self.assertEqual(c["packages"], ["fwupd"])
        self.assertFalse(c.get("aur") or c.get("pkgbuild") or c.get("unverified_packages") or c.get("iso_packages"),
                         "Arch's own package: no AUR build, no recipe of ours")
        self.assertIn(["fwupdtool", "modify-config", "fwupd", "P2pPolicy", "nothing"], c["after_install"],
                      "passim, which fwupd pulls in, would offer downloaded firmware to the local network")
        # with Secure Boot set up, fwupd's EFI program is signed with the computer's own keys by a pacman hook once it is
        # installed (so a plain `pacman -S fwupd` is covered too): the part's after_install does not call it a second time
        self.assertNotIn(["labyrinth-fwupd-secure-boot"], c["after_install"])
        pkgbuild = open(os.path.join(ROOT, "packages", "pkgbuilds", "labyrinth-tools", "PKGBUILD")).read()
        # installed by the package's `for b in ...; do install ... /usr/bin/$b` loop (not just named in its header comment)
        loop = re.search(r"^\s*for b in (.*?); do\s*\n\s*install -Dm755 .*?/usr/bin/\$b", pkgbuild, re.M | re.S)
        self.assertTrue(loop, "the program loop of labyrinth-tools' package()")
        words = loop.group(1).replace("\\\n", " ").split()
        cargo = open(os.path.join(ROOT, "packages", "tools", "Cargo.toml")).read()
        bins = re.findall(r'^\[\[bin\]\]\nname = "([^"]+)"', cargo, re.M)
        self.assertIn("labyrinth-fwupd-secure-boot", bins)
        # a systemd generator goes where systemd looks for generators instead (tests/test_boot_keeper.py)
        generators = re.findall(r'install -Dm755 "\$srcdir/target/release/([^"]+)" '
                                r'"\$pkgdir/usr/lib/systemd/system-generators/\1"', pkgbuild)
        # and the check that the keeper puts into signed start-up images is no command (built a second time, without any library)
        self.assertIn('install -Dm755 "$srcdir/static/$CARCH-unknown-linux-gnu/release/labyrinth-own-disk" '
                      '"$pkgdir/usr/lib/labyrinth/own-disk"', pkgbuild)
        self.assertEqual([b for b in bins if b not in words + generators + ["labyrinth-own-disk"]], [],
                         "every program of the crate is installed by the package")
        hooks = os.path.join(ROOT, "packages", "tools", "hooks")
        # installed: signed and configured once the program is there (an upgrade is another hook's, below)
        # removed: taken out of sbctl's list first, or every later `sbctl sign-all` exits 1 for the missing file
        for name, lines in (
            ("labyrinth-fwupd-secure-boot", ("Operation = Install", "Type = Path", "Target = usr/lib/fwupd/efi/fwupdx64.efi",
                                             "Target = usr/bin/fwupdtool", "When = PostTransaction", "Exec = /usr/bin/labyrinth-fwupd-secure-boot")),
            ("labyrinth-fwupd-secure-boot-remove", ("Operation = Remove", "Type = Path", "Target = usr/lib/fwupd/efi/fwupdx64.efi",
                                                    "When = PreTransaction", "Exec = /usr/bin/labyrinth-fwupd-secure-boot --remove")),
        ):
            hook = open(os.path.join(hooks, name + ".hook")).read()
            for line in lines:
                self.assertIn("\n" + line + "\n", hook, name + ": " + line)
            self.assertNotIn("Operation = Upgrade", hook)
            self.assertIn(f'install -Dm644 "$_src/hooks/{name}.hook" "$pkgdir/usr/share/libalpm/hooks/{name}.hook"', pkgbuild)
        # sbctl's own hook runs when fwupd-efi is upgraded, and so does ours before it: the target list covers the program's folder
        sbctl_hook = "/usr/share/libalpm/hooks/zz-sbctl.hook"
        if os.path.exists(sbctl_hook):
            self.assertIn("Target = usr/lib/**/efi/*.efi*", open(sbctl_hook).read())
        # its signed copy is made anew before that, whenever sbctl's hook runs: sbctl fails on a damaged one
        name = "97-labyrinth-fwupd-signed-copy"
        hook = open(os.path.join(hooks, name + ".hook")).read()
        self.assertIn("\nExec = /usr/bin/labyrinth-fwupd-secure-boot --again\n", hook)
        self.assertIn(f'install -Dm644 "$_src/hooks/{name}.hook" "$pkgdir/usr/share/libalpm/hooks/{name}.hook"', pkgbuild)
        self.assertLess(name + ".hook", os.path.basename(sbctl_hook), "pacman runs them in the order of their names")
        if os.path.exists(sbctl_hook):
            when = lambda text: sorted(re.findall(r"^(?:Type|Operation|Target|When) = .*$", text, re.M))
            self.assertEqual(when(hook), when(open(sbctl_hook).read()))
        self.assertFalse(c["proprietary"])
        self.assertFalse(any("firmware-updates" in p for p in self.comps["presets"].values()), "in no preset: never on an ISO")
        with open(os.path.join(ROOT, "profile", "packages.x86_64"), encoding="utf-8") as f:
            self.assertNotIn("fwupd", f.read().split(), "device software is only online")

    def test_offered_under_devices_and_ticked_by_the_hardware(self):
        e = self.entry
        self.assertEqual((e["group"], e["name"], e["components"]), ("Devices", "Firmware updates (fwupd, LVFS)", ["firmware-updates"]))
        self.assertNotIn("chosen_if_exists", e)
        self.assertNotIn("chosen", e)
        # any one of: a laptop, a Thunderbolt or USB4 controller (Yggdrasil's device offers since 2026-12-02)
        self.assertEqual(e["chosen_if_machine"], [{"battery": True}, {"present": "/sys/bus/thunderbolt/devices/domain0"}])
        # the fingerprint readers fwupd 2.1.10 updates (its elanfp, goodix-moc and synaptics-prometheus quirks), by exact device
        fp = e["chosen_if_usb"]
        self.assertTrue(all(re.fullmatch(r"[0-9a-f]{4}:[0-9a-f]{4}", v) for v in fp), "never a whole maker: they make touchpads too")
        self.assertEqual(fp, sorted(set(fp)))
        self.assertEqual(len(fp), 37)
        self.assertTrue({"06cb:00fc", "27c6:6594", "04f3:0c7e"} <= set(fp))
        self.assertNotIn("usb_kind", e)
        devices = [x["id"] for x in self.extras if x.get("group") == "Devices"]
        self.assertEqual(devices[-1], "firmware-updates", "after the vendors' tools, before This laptop")

    def test_every_machine_rule_uses_keys_yggdrasil_knows(self):
        known = {"cpu_vendor", "battery", "tablet_switch", "absent", "present"}
        for e in self.extras:
            rules = e.get("chosen_if_machine")
            if rules is None:
                continue
            rules = rules if isinstance(rules, list) else [rules]
            self.assertTrue(rules, e["id"])
            for r in rules:
                self.assertTrue(r and set(r) <= known, (e["id"], r))
                for k in ("absent", "present"):
                    self.assertTrue(r.get(k, "/").startswith("/"), (e["id"], k))

    def test_agora_and_the_docs_name_it(self):
        with open(os.path.join(AIROOTFS, "usr", "share", "labyrinth", "agora", "catalog.json"), encoding="utf-8") as f:
            catalog = json.load(f)
        apps = catalog["apps"] if isinstance(catalog, dict) else catalog
        entry = next(a for a in apps if a["id"] == "firmware-updates")
        self.assertEqual(entry["source"], {"type": "component", "id": "firmware-updates"}, "Settings opens Agora at this id")
        with open(os.path.join(ROOT, "docs", "COMPONENTS.md"), encoding="utf-8") as f:
            doc = f.read()
        self.assertRegex(doc, r"\| `firmware-updates` \| [0-9.]+ MiB \| 4 \|", "its size, worked out like the others")


class SpeechBootEntry(unittest.TestCase):
    """LAB-26: the live medium's boot entry with speech (accessibility=on) reads the text console aloud through archiso's units
    and espeakup, all of it on the live medium only, and the installer then ticks the screen reader (Yggdrasil's
    `chosen_if_cmdline`), which can be unticked. Reads the files only, so it runs without a Yggdrasil checkout."""

    WORD = "accessibility=on"
    UNITS = ("livecd-alsa-unmuter.service", "livecd-talk.service")
    FILES = ["/etc/systemd/system/livecd-alsa-unmuter.service", "/etc/systemd/system/livecd-talk.service",
             "/usr/local/bin/livecd-sound", "/usr/local/share/livecd-sound/asound.conf.in", "/usr/local/share/livecd-sound/LICENSE"]
    LINKS = ["/etc/systemd/system/sound.target.wants/livecd-alsa-unmuter.service",
             "/etc/systemd/system/multi-user.target.wants/livecd-talk.service"]
    # LAB-79: the live desktop's screen reader after the entry with speech
    READER = "labyrinth-live-screen-reader.service"
    # the install medium's entry with speech, and the rescue's (docs/RESCUE.md: the console read aloud, no desktop)
    SPEECH = ["02-archiso-speech-linux.conf", "06-archiso-rescue-speech-linux.conf"]

    def setUp(self):
        with open(EXTRAS, encoding="utf-8") as f:
            self.extras = json.load(f)["extras"]
        with open(COMPONENTS, encoding="utf-8") as f:
            self.comps = {c["id"]: c for c in json.load(f)["components"]}
        with open(os.path.join(ROOT, "packages", "tools", "src", "install_cleanup.rs"), encoding="utf-8") as f:
            self.cleanup = f.read()

    def read(self, *parts):
        with open(os.path.join(ROOT, *parts), encoding="utf-8") as f:
            return f.read()

    def test_only_the_speech_entry_says_the_word_and_both_units_wait_for_it(self):
        entries = os.path.join(ROOT, "profile", "efiboot", "loader", "entries")
        saying = []
        for n in sorted(os.listdir(entries)):
            options = re.findall(r"^options\s+(.*)$", self.read(entries, n), re.M)
            if any(self.WORD in o.split() for o in options):
                saying.append(n)
        self.assertEqual(saying, self.SPEECH)
        for u in self.UNITS:
            text = self.read("profile", "airootfs", "etc", "systemd", "system", u)
            self.assertIn(f"ConditionKernelCommandLine={self.WORD}\n", text, u)
        talk = self.read("profile", "airootfs", "etc", "systemd", "system", "livecd-talk.service")
        live = self.read("profile", "airootfs", "etc", "greetd", "live.toml")
        self.assertIn("vt = 7\n", live)
        self.assertIn("ExecStartPost=/usr/bin/chvt 7\n", talk, "back to the live desktop's console, not a text one")
        self.assertIn("ExecStartPost=systemctl start espeakup.service\n", talk)

    @unittest.skipUnless(shutil.which("systemd-analyze"), "systemd-analyze is not installed")
    def test_the_units_run_after_the_entry_with_speech_only(self):
        """Each Linux boot entry's kernel line given to systemd as its own (SYSTEMD_PROC_CMDLINE), and the units' conditions
        evaluated from the files on the medium. A user manager wants a runtime folder (CI's account has none): a private one."""
        entries = os.path.join(ROOT, "profile", "efiboot", "loader", "entries")
        units = [("--system", "system", u) for u in self.UNITS] + [("--user", "user", self.READER)]
        tried = []
        runtime = tempfile.TemporaryDirectory()
        self.addCleanup(runtime.cleanup)
        for n in sorted(os.listdir(entries)):
            options = re.findall(r"^options\s+(.*)$", self.read(entries, n), re.M)
            if not options:
                continue
            for mode, folder, unit in units:
                env = dict(os.environ, SYSTEMD_PROC_CMDLINE=" ".join(options), XDG_RUNTIME_DIR=runtime.name,
                           SYSTEMD_UNIT_PATH=os.path.join(AIROOTFS, "etc", "systemd", folder))
                r = subprocess.run(["systemd-analyze", mode, "condition", f"--unit={unit}"], env=env, capture_output=True,
                                   text=True, timeout=60)
                # the verdict, not an error that also exits 1 (a manager that could not start, a unit not found)
                verdict = r.stderr.strip().splitlines()[-1:]
                self.assertIn(verdict, (["Conditions succeeded."], ["Conditions failed."]), (n, unit, r.stderr))
                self.assertEqual(verdict == ["Conditions succeeded."], n in self.SPEECH, (n, unit, r.stderr))
            tried.append(n)
        self.assertIn("01-archiso-linux.conf", tried)
        self.assertIn("02-archiso-speech-linux.conf", tried)

    def test_the_live_desktop_starts_the_screen_reader_after_it(self):
        """LAB-79: after the entry with speech the live session starts Orca by itself, through the desktop's own switch, so
        the installer can be heard without Super+Alt+S; on the live medium only."""
        unit = self.read("profile", "airootfs", "etc", "systemd", "user", self.READER)
        self.assertIn(f"ConditionKernelCommandLine={self.WORD}\n", unit)
        self.assertIn("ExecStart=-/usr/bin/yggdrasil-screen-reader\n", unit, "its notification may fail; Orca runs anyway")
        self.assertIn("Type=oneshot\nRemainAfterExit=yes\n", unit, "Orca, started in the unit's group, outlives the switch")
        self.assertIn("PartOf=graphical-session.target\nAfter=graphical-session.target\n", unit, "and ends with the session")
        self.assertIn("WantedBy=xdg-desktop-autostart.target\n", unit)
        link = f"/etc/systemd/user/xdg-desktop-autostart.target.wants/{self.READER}"
        build = self.read("scripts", "build.sh")
        self.assertIn('userd="$profile_build_dir/airootfs/etc/systemd/user"', build)
        self.assertIn(f"ln -sf /etc/systemd/user/{self.READER} \\\n  \"$userd/{link.removeprefix('/etc/systemd/user/')}\"",
                      build)
        packaged = subprocess.run([os.path.join(ROOT, "scripts", "system-files.sh")], check=True, capture_output=True,
                                  text=True).stdout.split()
        self.assertNotIn(f"/etc/systemd/user/{self.READER}", packaged, "labyrinth-system-files must not bring it")
        for f in (f"/etc/systemd/user/{self.READER}", link):
            self.assertIn(f'"{f}"', self.cleanup, f"{f}: labyrinth-install-cleanup removes it")
        # never in the live user's home: the clean-up seeds every new account's /etc/skel from /home/live/.config
        for _, _, files in os.walk(os.path.join(AIROOTFS, "home", "live")):
            self.assertNotIn(self.READER, files)
        self.assertIn("orca", self.read("profile", "packages.x86_64").split(), "Orca is on the medium")

    @unittest.skipUnless(os.path.isfile(os.path.join(YGG, "packages", "compositor", "src", "shortcuts.rs")),
                         f"no Yggdrasil checkout at {YGG}")
    def test_it_runs_what_super_alt_s_runs(self):
        """The switch the unit runs is the one Yggdrasil's compositor binds to Super+Alt+S, from a package on the medium, and
        Yggdrasil's session starts the autostart target the unit is linked into."""
        def ygg(*parts):
            with open(os.path.join(YGG, *parts), encoding="utf-8") as f:
                return f.read()
        prog = re.search(r'b\("Super\+Alt\+S", exec\("([^"]+)"\)', ygg("packages", "compositor", "src", "shortcuts.rs")).group(1)
        self.assertIn(f"ExecStart=-/usr/bin/{prog}\n", self.read("profile", "airootfs", "etc", "systemd", "user", self.READER))
        self.assertIn(f'"$pkgdir/usr/bin/{prog}"', ygg("packages", "pkgbuilds", "yggdrasil-session-base", "PKGBUILD"))
        self.assertIn("yggdrasil-session-base", self.read("profile", "packages.base").split())
        target = ygg("packages", "session", "systemd", "yggdrasil-session.target")
        self.assertRegex(target, r"(?m)^Wants=.*\bxdg-desktop-autostart\.target\b")
        self.assertRegex(target, r"(?m)^BindsTo=graphical-session\.target$")

    def test_no_entry_starts_udev_settle(self):
        """LAB-81: archiso's unmuter wanted systemd-udev-settle.service. A condition is checked only when its unit is about to
        run, after what the unit wants is queued, so every start-up ran that deprecated service, the entries without speech
        too. Nothing on the medium pulls it in now; the unmuter waits for udev itself, behind its condition."""
        pulls = re.compile(r"^(Wants|Requires|Requisite|BindsTo|Upholds)=.*\bsystemd-udev-settle\.service\b", re.M)
        for d, _, files in os.walk(os.path.join(AIROOTFS, "etc", "systemd")):
            for n in files:
                p = os.path.join(d, n)
                self.assertNotEqual(n, "systemd-udev-settle.service", f"{p}: a link pulls it in")
                if not os.path.islink(p):
                    self.assertNotRegex(self.read(p), pulls, p)
        self.assertNotIn("systemd-udev-settle", self.read("scripts", "build.sh"), "nor a link scripts/build.sh makes")
        unmuter = self.read("profile", "airootfs", "etc", "systemd", "system", "livecd-alsa-unmuter.service")
        self.assertIn("ExecStartPre=-/usr/bin/udevadm settle\n", unmuter, "the sound cards' udev events handled first")
        self.assertIn("After=systemd-udev-trigger.service sound.target\n", unmuter)
        self.assertIn("ExecStart=/usr/local/bin/livecd-sound -u\n", unmuter)
        self.assertIn("WantedBy=sound.target\n", unmuter)
        self.assertIn("Changed for Labyrinth OS on 2026-12-02", unmuter, "archiso's GPL: the change is said in the file")
        self.assertIn("`livecd-alsa-unmuter.service` changed", self.read("THIRD_PARTY_NOTICES.md"))

    def test_the_font_for_east_asia_is_ticked_with_its_languages(self):
        """YGG-678: 190 MB, so not on the medium; Yggdrasil's Settings names the component's id."""
        e = next(x for x in self.extras if x["id"] == "east-asian-fonts")
        self.assertEqual((e["group"], e["components"], e["chosen_if_language"]), ("Languages", ["east-asian-fonts"], ["ja", "zh", "ko"]))
        for other in ("chosen", "chosen_if_exists", "chosen_if_usb", "chosen_if_machine", "chosen_if_cmdline"):
            self.assertNotIn(other, e, "nobody else is asked for the download")
        self.assertEqual(self.comps["east-asian-fonts"]["packages"], ["noto-fonts-cjk"])
        for packages in ("packages.x86_64", "packages.base"):
            self.assertNotIn("noto-fonts-cjk", self.read("profile", packages).split())
        catalog = json.loads(self.read("profile", "airootfs", "usr", "share", "labyrinth", "agora", "catalog.json"))
        app = next(a for a in catalog["apps"] if a["id"] == "east-asian-fonts")
        self.assertEqual(app["source"], {"type": "component", "id": "east-asian-fonts"})

    def test_the_installer_ticks_the_screen_reader_after_it(self):
        e = next(x for x in self.extras if x["id"] == "accessibility")
        self.assertEqual((e["group"], e["components"], e["chosen_if_cmdline"]), ("Accessibility", ["accessibility"], self.WORD))
        for other in ("chosen", "chosen_if_exists", "chosen_if_usb", "chosen_if_machine"):
            self.assertNotIn(other, e, "ticked only after the boot entry with speech")
        self.assertEqual(self.comps["accessibility"]["packages"], ["orca", "speech-dispatcher", "espeak-ng", "brltty"])
        iso = self.read("profile", "packages.x86_64").split()
        self.assertTrue({"orca", "speech-dispatcher", "espeak-ng", "brltty"} <= set(iso),
                        "on the medium: ticked it is kept, unticked removed, so not on every machine")
        self.assertNotIn("orca", self.read("profile", "packages.base").split(), "not in the base system")

    def test_its_packages_are_on_the_medium_only(self):
        listed = re.search(r"LIVE_PACKAGES: \[&str; \d+\] = \[([^\]]*)\]", self.cleanup).group(1)
        live = re.findall(r'"([^"]+)"', listed)
        # with archiso's start-up image hooks (LiveMediumPackages)
        self.assertEqual(live, ["espeakup", "livecd-sounds", "alsa-utils", "mkinitcpio-archiso"])
        base = self.read("profile", "packages.base").split("\n")
        iso = self.read("profile", "packages.x86_64").split()
        for p in live:
            self.assertIn(p, base, "on every medium")
            self.assertIn(p, iso)
            self.assertFalse([c for c, v in self.comps.items() if p in v.get("packages", []) + v.get("iso_packages", [])],
                             f"{p}: no component keeps it on an installed system")

    def test_its_files_are_on_the_medium_only(self):
        packaged = subprocess.run([os.path.join(ROOT, "scripts", "system-files.sh")], check=True, capture_output=True,
                                  text=True).stdout.split()
        build = self.read("scripts", "build.sh")
        profiledef = self.read("profile", "profiledef.sh")
        self.assertIn('["/usr/local/bin/livecd-sound"]="0:0:755"', profiledef)
        for f in self.FILES:
            self.assertTrue(os.path.isfile(AIROOTFS + f), f)
            self.assertNotIn(f, packaged, f"{f}: labyrinth-system-files must not bring it to installed systems")
            self.assertIn(f'"{f}"', self.cleanup, f"{f}: labyrinth-install-cleanup removes it")
        for link in self.LINKS:
            self.assertIn(f'"$sysd/{link.removeprefix("/etc/systemd/system/")}"', build, link)
            self.assertIn(f'"{link}"', self.cleanup, f"{link}: labyrinth-install-cleanup removes it")
        with open(AIROOTFS + "/usr/local/bin/livecd-sound", encoding="utf-8") as f:
            self.assertIn("SPDX-License-Identifier: GPL-3.0-or-later", f.read(), "archiso's notice kept")
        notices = self.read("THIRD_PARTY_NOTICES.md")
        self.assertIn("archiso", notices)


class LiveMediumPackages(unittest.TestCase):
    """LAB-82: archiso's hooks for the live medium's start-up image (mkinitcpio-archiso) stay off installed systems: the
    install's clean-up removes the package, and nothing an installed system keeps puts one of its hooks in an image."""

    HOOKS = ("archiso", "archiso_loop_mnt", "archiso_pxe_common", "archiso_pxe_http", "archiso_pxe_nbd", "archiso_pxe_nfs",
             "archiso_kms")

    def read(self, *parts):
        with open(os.path.join(ROOT, *parts), encoding="utf-8") as f:
            return f.read()

    def test_the_clean_up_removes_archisos_hooks(self):
        cleanup = self.read("packages", "tools", "src", "install_cleanup.rs")
        listed = re.findall(r'"([^"]+)"', re.search(r"LIVE_PACKAGES: \[&str; \d+\] = \[([^\]]*)\]", cleanup).group(1))
        self.assertIn("mkinitcpio-archiso", listed)
        self.assertIn("mkinitcpio-archiso", self.read("profile", "packages.base").split("\n"), "the medium's image needs it")
        self.assertIn('"/etc/mkinitcpio.conf.d/archiso.conf"', cleanup, "the live image's HOOKS line goes with the live files")

    def test_no_installed_image_asks_for_them(self):
        """The drop-ins an installed system keeps (those on the medium) only look for archiso's hook to leave the live image
        alone; none adds one. The presets are Labyrinth's own, which name no hooks (test_install_cleanup.sh)."""
        names = "|".join(self.HOOKS)
        adds = re.compile(rf"HOOKS(\+?=\(|\[[^\]]*\]=)[^)\n]*\b({names})\b")
        conf_d = os.path.join(AIROOTFS, "etc", "mkinitcpio.conf.d")
        kept = [os.path.join(conf_d, n) for n in sorted(os.listdir(conf_d)) if n != "archiso.conf"]
        self.assertGreaterEqual(len(kept), 3)
        for p in kept:
            self.assertNotRegex(self.read(p), adds, p)
        self.assertRegex(self.read(conf_d, "archiso.conf"), adds, "the pattern finds the live image's own line")



class MemoryTester(unittest.TestCase):
    """LAB-82: installed systems keep memtest86+-efi, and its .efi files are there from the first start: the installer
    integration names the package in boot_files_from_medium, so Yggdrasil's install program copies them from the medium's
    /boot/memtest86+ (where mkarchiso puts them; it empties the image's /boot) into the new system's /boot, checked against the
    package's record. Reads the files only."""

    def read(self, *parts):
        with open(os.path.join(ROOT, *parts), encoding="utf-8") as f:
            return f.read()

    def test_the_installer_takes_its_boot_files_from_the_medium(self):
        self.assertEqual(conf_values()["boot_files_from_medium"].split(), ["memtest86+-efi"])
        self.assertIn("memtest86+-efi", self.read("profile", "packages.base").split("\n"), "in every image")
        self.assertNotIn("memtest86+", self.read("packages", "tools", "src", "install_cleanup.rs"), "the clean-up keeps it")
        # the medium's own entry starts the copy mkarchiso put in the medium's /boot/memtest86+, the package's path, which the
        # install program looks for under the medium
        entry = self.read("profile", "efiboot", "loader", "entries", "04-archiso-memtest86+x64.conf")
        self.assertRegex(entry, r"(?m)^efi\s+/boot/memtest86\+/memtest86x64\.efi$")

    def test_yggdrasils_install_program_reads_the_key(self):
        conf = os.path.join(YGG, "packages", "install-system", "src", "conf.rs")
        if not os.path.isfile(conf):
            self.skipTest(f"no Yggdrasil checkout at {YGG}")
        with open(conf, encoding="utf-8") as f:
            self.assertIn('conf.text("boot_files_from_medium")', f.read())


# mkinitcpio 42's own settings (its package's /etc/mkinitcpio.conf, which the image keeps as it is), as far as HOOKS go
MKINITCPIO_CONF = """MODULES=()
BINARIES=()
FILES=()
HOOKS=(base systemd autodetect microcode modconf kms keyboard sd-vconsole block filesystems fsck)
"""
# the drop-in Yggdrasil's install program writes for an encrypted disk on systemd-boot (install-system's initramfs(), YGG-454)
ENCRYPT_DROP_IN = """# Written by yggdrasil-install-system: the system disk is encrypted. "sd-encrypt" opens it (before resume and filesystems)
# as /etc/crypttab says, and asks for its password.
if [[ " ${HOOKS[*]} " != *" encrypt "* && " ${HOOKS[*]} " != *" sd-encrypt "* ]]; then
  _ly=()
  for _h in "${HOOKS[@]}"; do
    [[ $_h == resume || $_h == filesystems ]] && [[ " ${_ly[*]} " != *" sd-encrypt "* ]] && _ly+=(sd-encrypt)
    _ly+=("$_h")
  done
  HOOKS=("${_ly[@]}")
  unset _ly _h
fi
"""
VOLATILE = "labyrinth-snapshot-volatile.conf"
# LAB-154: the boot menu's hook in the start-up image, on a system that starts through systemd-boot (tests/test_boot_menu_hook.sh)
BOOT_MENU = "labyrinth-boot-menu.conf"
# LAB-143: the driver for /boot in the start-up image, on a system that starts through systemd-boot
BOOT_FAT = "labyrinth-boot-fat.conf"
# LAB-174: the hook that keeps the boot screen's text from logging fc-match errors, in every image (tests/test_plymouth_font_hook.sh)
PLYMOUTH_FONT = "labyrinth-plymouth-font.conf"
DISK_LINK = "labyrinth-disk-link.conf"
# LAB-277: Num Lock on at the disk's password prompt (tests/test_num_lock_hook.sh)
NUM_LOCK = "labyrinth-num-lock.conf"
# LAB-170: the boot screen looks at the graphics card again once its screens are known (tests/test_plymouth_card_hook.sh)
PLYMOUTH_CARD = "labyrinth-plymouth-card.conf"


class SystemdBoot(unittest.TestCase):
    """LAB-132: the install starts the system through systemd-boot and unified kernel images (labyrinth-installer.conf's
    boot_loader; TheIntegrationFile). What the image needs for it: objcopy for an image that mkinitcpio makes itself, by a preset of
    somebody's own or once labyrinth-tools is gone (binutils, in the base list), none of GRUB's packages, and sd-volatile in every
    start-up image built with systemd, for the older versions the menu offers
    (systemd.volatile=overlay on their command line), from a drop-in that labyrinth-system-files ships, so systems installed
    before it get it with an update; it keeps the systemd and sd-encrypt hooks an encrypted disk needs. LAB-154: likewise the
    boot menu's hook (labyrinth-boot-menu), in every image built with systemd on a system that starts through systemd-boot and
    in no other. Reads the files and runs bash; no root."""

    def setUp(self):
        # /etc/kernel/cmdline, which labyrinth-boot-menu.conf looks for (only the installer writes it, on systemd-boot): a file
        # of the test's own, there or not, never this computer's
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.cmdline = {True: os.path.join(d.name, "cmdline"), False: os.path.join(d.name, "absent")}
        open(self.cmdline[True], "w").close()

    def read(self, *parts):
        with open(os.path.join(ROOT, *parts), encoding="utf-8") as f:
            return f.read()

    def test_the_lists_have_objcopy_and_none_of_grubs_packages(self):
        for name in ("packages.base", "packages.x86_64"):
            listed = [l for l in self.read("profile", name).split("\n") if l and not l.startswith("#")]
            self.assertIn("binutils", listed, name)
            for p in ("grub", "grub-btrfs", "os-prober"):
                self.assertNotIn(p, listed, f"{name}: {p}")
            # what systemd-boot's installs still use: the firmware's entry, Secure Boot, snapshots, the memory tester
            for p in ("efibootmgr", "sbctl", "snapper", "memtest86+-efi", "mkinitcpio"):
                self.assertIn(p, listed, f"{name}: {p}")

    def test_no_package_of_ours_in_the_image_brings_grubs_packages_back(self):
        # the installed system is a copy of the live image, so a dependency of a package the image lists stays on every install:
        # grub there would bring /etc/default/grub, which Settings' boot screen takes for a GRUB system, and grub-mkconfig
        # writing into a /boot that systemd-boot owns. Labyrinth's and Yggdrasil's own recipes, followed through each other
        pkgbuilds = {}
        for base in (ROOT, YGG):
            folder = os.path.join(base, "packages", "pkgbuilds")
            for n in sorted(os.listdir(folder)) if os.path.isdir(folder) else []:
                if os.path.isfile(os.path.join(folder, n, "PKGBUILD")):
                    pkgbuilds.setdefault(n, os.path.join(folder, n))
        if not os.path.isdir(os.path.join(YGG, "packages", "pkgbuilds")):
            self.skipTest(f"no Yggdrasil checkout at {YGG}")

        def depends(folder):
            out = subprocess.run(["bash", "-c", 'cd "$1" && source ./PKGBUILD >/dev/null 2>&1; printf "%s\\n" "${depends[@]}"', "_",
                                  folder], check=True, capture_output=True, text=True).stdout
            return [re.split(r"[<>=]", d, maxsplit=1)[0] for d in out.split()]

        for name in ("packages.base", "packages.x86_64"):
            queue = [(l, l) for l in self.read("profile", name).split("\n") if l in pkgbuilds]
            seen = set()
            while queue:
                pkg, via = queue.pop()
                if pkg in seen:
                    continue
                seen.add(pkg)
                for d in depends(pkgbuilds[pkg]):
                    self.assertNotIn(d, ("grub", "grub-btrfs", "os-prober"), f"{name}: {via} depends on {d} ({pkgbuilds[pkg]})")
                    if d in pkgbuilds:
                        queue.append((d, f"{via} -> {d}"))

    def test_the_volatile_and_boot_menu_drop_ins_are_packaged(self):
        packaged = subprocess.run([os.path.join(ROOT, "scripts", "system-files.sh")], check=True, capture_output=True,
                                  text=True).stdout.split()
        for path in ("/etc/mkinitcpio.conf.d/" + VOLATILE, "/etc/mkinitcpio.conf.d/" + BOOT_MENU, "/etc/mkinitcpio.conf.d/" + BOOT_FAT,
                     "/usr/lib/initcpio/install/labyrinth-boot-menu",
                     "/usr/lib/initcpio/labyrinth/labyrinth-boot-menu-initrd.service"):
            self.assertIn(path, packaged, "labyrinth-system-files brings it to every install")

    def resolve(self, drop_ins, main=MKINITCPIO_CONF, what="HOOKS"):
        """WHAT (HOOKS or MODULES) as mkinitcpio 42 reads it (/usr/bin/mkinitcpio): the main settings, then every drop-in, in `sort -V`
        order, in one file that bash sources; and the status of that `.`, which mkinitcpio stops on when it is not 0."""
        with tempfile.TemporaryDirectory() as d:
            os.makedirs(os.path.join(d, "mkinitcpio.conf.d"))
            with open(os.path.join(d, "mkinitcpio.conf"), "w", encoding="utf-8") as f:
                f.write(main)
            for name, text in drop_ins.items():
                with open(os.path.join(d, "mkinitcpio.conf.d", name), "w", encoding="utf-8") as f:
                    f.write(text)
            script = r"""f=$1/mkinitcpio.conf
mapfile -d '' names < <(LC_ALL=C.UTF-8 find "$f.d" -maxdepth 1 -xtype f -name '*.conf' -print0 | sed -z 's/.*\///' | LC_ALL=C.UTF-8 sort -zVu)
cat -- "$f" >"$1/all"
for n in "${names[@]}"; do cat -- "$f.d/$n" >>"$1/all"; done
. "$1/all"
status=$?
declare -n list=$2
printf '%s\n' "$status" "${list[@]}"
"""
            out = subprocess.run(["bash", "-c", script, "bash", d, what], check=True, capture_output=True, text=True).stdout
        status, *names = out.splitlines()
        return int(status), names

    def image_drop_ins(self, systemd_boot=True):
        """The drop-ins an installed system has from the image (archiso.conf is the live medium's: the clean-up removes it), on
        a system that starts through systemd-boot or not."""
        conf_d = os.path.join(AIROOTFS, "etc", "mkinitcpio.conf.d")
        drop_ins = {n: self.read(conf_d, n) for n in sorted(os.listdir(conf_d)) if n != "archiso.conf"}
        test = "[[ -e /etc/kernel/cmdline && "
        for name in (BOOT_MENU, BOOT_FAT):
            self.assertEqual(drop_ins[name].count(test), 1)
            drop_ins[name] = drop_ins[name].replace(test, f"[[ -e {self.cmdline[systemd_boot]} && ")
        return drop_ins

    def test_an_image_built_with_systemd_gets_sd_volatile_and_keeps_its_hooks(self):
        for encrypted in (True, False):
            with self.subTest(encrypted=encrypted):
                drop_ins = self.image_drop_ins()
                self.assertIn(VOLATILE, drop_ins)
                if encrypted:
                    drop_ins["labyrinth-encrypt.conf"] = ENCRYPT_DROP_IN
                without = {n: t for n, t in drop_ins.items() if n != VOLATILE}
                status, hooks = self.resolve(drop_ins)
                self.assertEqual(status, 0)
                self.assertEqual(hooks, self.resolve(without)[1] + ["sd-volatile"], "sd-volatile added after the others, nothing else changed")
                self.assertIn("systemd", hooks)
                self.assertEqual("sd-encrypt" in hooks, encrypted)
                if encrypted:
                    self.assertLess(hooks.index("sd-encrypt"), hooks.index("filesystems"))

    def test_a_systemd_boot_image_gets_the_boot_menu_hook_and_a_grub_one_does_not(self):
        for encrypted in (True, False):
            with self.subTest(encrypted=encrypted):
                sd_boot, grub = self.image_drop_ins(systemd_boot=True), self.image_drop_ins(systemd_boot=False)
                if encrypted:
                    sd_boot["labyrinth-encrypt.conf"] = grub["labyrinth-encrypt.conf"] = ENCRYPT_DROP_IN
                status, hooks = self.resolve(sd_boot)
                self.assertEqual(status, 0)
                self.assertEqual(hooks.count("labyrinth-boot-menu"), 1)
                # appended, after the systemd hook, which makes the image one that runs units
                self.assertLess(hooks.index("systemd"), hooks.index("labyrinth-boot-menu"))
                without = {n: t for n, t in grub.items() if n != BOOT_MENU}
                self.assertEqual([h for h in hooks if h != "labyrinth-boot-menu"], self.resolve(without)[1], "nothing else changed")
                self.assertEqual(self.resolve(grub), self.resolve(without), "on GRUB the image stays as it was")
                self.assertEqual("sd-encrypt" in hooks, encrypted)

    def test_a_systemd_boot_image_has_the_driver_for_boot(self):
        sd_boot, grub = self.image_drop_ins(systemd_boot=True), self.image_drop_ins(systemd_boot=False)
        self.assertEqual(self.resolve(sd_boot, what="MODULES"), (0, ["vfat"]))
        self.assertEqual(self.resolve(grub, what="MODULES"), (0, []))
        # those of a person's own stay, and it is not there twice. As the last file read, it leaves no failing status either way
        for main, modules in (("MODULES=(btrfs xfs)\n", ["btrfs", "xfs", "vfat"]), ("MODULES=(vfat btrfs)\n", ["vfat", "btrfs"]),
                              ("", ["vfat"]),
                              # mkinitcpio takes a string of them as well, and splits it itself while it is no list
                              ('MODULES="xfs nfs"\n', ["xfs", "nfs", "vfat"]), ('MODULES="btrfs"\n', ["btrfs", "vfat"])):
            self.assertEqual(self.resolve({BOOT_FAT: sd_boot[BOOT_FAT]}, main, "MODULES"), (0, modules))
        self.assertEqual(self.resolve({BOOT_FAT: grub[BOOT_FAT]}, "MODULES=(btrfs)\n", "MODULES"), (0, ["btrfs"]))

    def test_every_image_gets_the_disk_link_hook_once_and_keeps_its_hooks(self):
        """LAB-228: with GRUB and with systemd-boot, encrypted or not (the hook adds nothing without an encrypted disk,
        tests/test_disk_link_hook.sh)."""
        packaged = subprocess.run([os.path.join(ROOT, "scripts", "system-files.sh")], check=True, capture_output=True,
                                  text=True).stdout.split()
        for path in ("/etc/mkinitcpio.conf.d/" + DISK_LINK, "/usr/lib/initcpio/install/labyrinth-disk-link",
                     "/usr/lib/udev/rules.d/66-labyrinth-disk-link.rules"):
            self.assertIn(path, packaged, "labyrinth-system-files brings it to every install")
        for encrypted in (True, False):
            with self.subTest(encrypted=encrypted):
                drop_ins = self.image_drop_ins()
                self.assertIn(DISK_LINK, drop_ins)
                if encrypted:
                    drop_ins["labyrinth-encrypt.conf"] = ENCRYPT_DROP_IN
                without = {n: t for n, t in drop_ins.items() if n != DISK_LINK}
                status, hooks = self.resolve(drop_ins)
                self.assertEqual((status, hooks.count("labyrinth-disk-link")), (0, 1))
                self.assertEqual([h for h in hooks if h != "labyrinth-disk-link"], self.resolve(without)[1], "the others stay")

    def test_every_image_gets_the_num_lock_hook_once_and_keeps_its_hooks(self):
        """LAB-277: with GRUB and with systemd-boot, encrypted or not (the unit leaves laptops alone, and the login screen's
        choice can switch it off: tests/test_num_lock_hook.sh)."""
        packaged = subprocess.run([os.path.join(ROOT, "scripts", "system-files.sh")], check=True, capture_output=True,
                                  text=True).stdout.split()
        for path in ("/etc/mkinitcpio.conf.d/" + NUM_LOCK, "/usr/lib/initcpio/install/labyrinth-num-lock",
                     "/usr/lib/initcpio/labyrinth/labyrinth-num-lock.service"):
            self.assertIn(path, packaged, "labyrinth-system-files brings it to every install")
        for systemd_boot in (True, False):
            for encrypted in (True, False):
                with self.subTest(systemd_boot=systemd_boot, encrypted=encrypted):
                    drop_ins = self.image_drop_ins(systemd_boot=systemd_boot)
                    self.assertIn(NUM_LOCK, drop_ins)
                    if encrypted:
                        drop_ins["labyrinth-encrypt.conf"] = ENCRYPT_DROP_IN
                    without = {n: t for n, t in drop_ins.items() if n != NUM_LOCK}
                    status, hooks = self.resolve(drop_ins)
                    self.assertEqual((status, hooks.count("labyrinth-num-lock")), (0, 1))
                    self.assertEqual([h for h in hooks if h != "labyrinth-num-lock"], self.resolve(without)[1], "the others stay")

    def test_every_image_gets_the_plymouth_font_hook_after_plymouth_and_keeps_its_hooks(self):
        """LAB-174: appended to every image's list, once, so that it runs after plymouth's wherever that is; nothing else
        changes. The hook itself adds nothing to an image without Plymouth (tests/test_plymouth_font_hook.sh)."""
        packaged = subprocess.run([os.path.join(ROOT, "scripts", "system-files.sh")], check=True, capture_output=True,
                                  text=True).stdout.split()
        for path in ("/etc/mkinitcpio.conf.d/" + PLYMOUTH_FONT, "/usr/lib/initcpio/install/labyrinth-plymouth-font"):
            self.assertIn(path, packaged, "labyrinth-system-files brings it to every install")
        boot_screen = MKINITCPIO_CONF.replace(" kms ", " kms plymouth ")
        self.assertNotEqual(boot_screen, MKINITCPIO_CONF)
        for encrypted in (True, False):
            with self.subTest(encrypted=encrypted):
                drop_ins = self.image_drop_ins()
                self.assertIn(PLYMOUTH_FONT, drop_ins)
                if encrypted:
                    drop_ins["labyrinth-encrypt.conf"] = ENCRYPT_DROP_IN
                without = {n: t for n, t in drop_ins.items() if n != PLYMOUTH_FONT}
                for main in (MKINITCPIO_CONF, boot_screen):
                    status, hooks = self.resolve(drop_ins, main)
                    self.assertEqual(status, 0)
                    self.assertEqual(hooks.count("labyrinth-plymouth-font"), 1)
                    self.assertEqual([h for h in hooks if h != "labyrinth-plymouth-font"], self.resolve(without, main)[1],
                                     "nothing else changed")
                    self.assertEqual("sd-encrypt" in hooks, encrypted)
                    if "plymouth" in hooks:
                        self.assertLess(hooks.index("plymouth"), hooks.index("labyrinth-plymouth-font"))
                self.assertIn("plymouth", self.resolve(drop_ins, boot_screen)[1])

    def test_every_image_gets_the_plymouth_card_hook_after_plymouth_and_keeps_its_hooks(self):
        """LAB-170: appended to every image's list, once, after plymouth's. The hook itself adds nothing to an image without
        Plymouth (tests/test_plymouth_card_hook.sh)."""
        packaged = subprocess.run([os.path.join(ROOT, "scripts", "system-files.sh")], check=True, capture_output=True,
                                  text=True).stdout.split()
        for path in ("/etc/mkinitcpio.conf.d/" + PLYMOUTH_CARD, "/usr/lib/initcpio/install/labyrinth-plymouth-card",
                     "/usr/lib/initcpio/labyrinth/90-labyrinth-plymouth-card.rules"):
            self.assertIn(path, packaged, "labyrinth-system-files brings it to every install")
        boot_screen = MKINITCPIO_CONF.replace(" kms ", " kms plymouth ")
        self.assertNotEqual(boot_screen, MKINITCPIO_CONF)
        for systemd_boot in (True, False):
            for encrypted in (True, False):
                with self.subTest(systemd_boot=systemd_boot, encrypted=encrypted):
                    drop_ins = self.image_drop_ins(systemd_boot=systemd_boot)
                    self.assertIn(PLYMOUTH_CARD, drop_ins)
                    if encrypted:
                        drop_ins["labyrinth-encrypt.conf"] = ENCRYPT_DROP_IN
                    without = {n: t for n, t in drop_ins.items() if n != PLYMOUTH_CARD}
                    for main in (MKINITCPIO_CONF, boot_screen):
                        status, hooks = self.resolve(drop_ins, main)
                        self.assertEqual((status, hooks.count("labyrinth-plymouth-card")), (0, 1))
                        self.assertEqual([h for h in hooks if h != "labyrinth-plymouth-card"], self.resolve(without, main)[1],
                                         "the others stay")
                    self.assertLess(hooks.index("plymouth"), hooks.index("labyrinth-plymouth-card"))

    def test_other_images_are_left_alone(self):
        volatile = self.read("profile", "airootfs", "etc", "mkinitcpio.conf.d", VOLATILE)
        boot_menu = self.image_drop_ins(systemd_boot=True)[BOOT_MENU]
        busybox = "HOOKS=(base udev autodetect microcode modconf kms keyboard keymap block encrypt filesystems fsck)\n"
        # a busybox image (an older install may have one) with this drop-in alone, so it is the last thing read, where a failing
        # status would be that of the settings: no sd-volatile, and the settings still read without an error
        for name, text in ((VOLATILE, volatile), (BOOT_MENU, boot_menu)):
            self.assertEqual(self.resolve({name: text}, busybox),
                             (0, "base udev autodetect microcode modconf kms keyboard keymap block encrypt filesystems fsck".split()))
        # the live medium's (its preset names archiso.conf alone, so mkinitcpio reads no drop-in; nor would its hooks take it)
        live = self.read("profile", "airootfs", "etc", "mkinitcpio.conf.d", "archiso.conf")
        status, hooks = self.resolve({"archiso.conf": live, VOLATILE: volatile, BOOT_MENU: boot_menu})
        self.assertEqual((status, "sd-volatile" in hooks, "labyrinth-boot-menu" in hooks), (0, False, False))
        self.assertIn("archiso_config='/etc/mkinitcpio.conf.d/archiso.conf'",
                      self.read("profile", "airootfs", "etc", "mkinitcpio.d", "linux-cachyos.preset"))
        # read twice, added once
        self.assertEqual(self.resolve({VOLATILE: volatile}, MKINITCPIO_CONF + volatile)[1].count("sd-volatile"), 1)


class SnapshotsBeforeUpdates(unittest.TestCase):
    """LAB-109, LAB-212: each update has a snapshot from before it, snapper's kind "pre", which `labyrinth-rollback last-update` and
    Settings' "Before a change" go back to. labyrinth-snapshot (labyrinth-tools, which every install has) takes it by a pacman hook, for
    snapper's configuration "root", which the installer's last step makes. snap-pac did that before: it stays where it is installed,
    with its hooks switched off, and new installs do not get it. Reads the files only."""

    HOOKS = {"05-labyrinth-snapshot.hook": ("PreTransaction", "pre"), "zz-snapshot-labyrinth.hook": ("PostTransaction", "post")}

    def read(self, *parts):
        with open(os.path.join(ROOT, *parts), encoding="utf-8") as f:
            return f.read()

    def recipe(self):
        return self.read("packages", "pkgbuilds", "labyrinth-tools", "PKGBUILD")

    def words(self, name):
        """The words of an array in labyrinth-tools' recipe."""
        recipe = self.recipe()
        lex = shlex.shlex(recipe[re.search(rf"(?m)^{name}=\(", recipe).end():], posix=True, punctuation_chars="()")
        return list(iter(lex.get_token, ")"))

    def test_every_image_has_snapper_and_none_has_snap_pac(self):
        for name in ("packages.base", "packages.x86_64"):
            listed = self.read("profile", name).split("\n")
            self.assertIn("snapper", listed, name)
            self.assertNotIn("snap-pac", listed, name)
        self.assertIn("labyrinth-tools", self.read("profile", "packages.base").split("\n"))
        self.assertIn("snapper", self.words("depends"))

    def test_the_package_says_nothing_about_snap_pac_to_pacman(self):
        """[labyrinth] is the last repository, so a replaces of ours is never read, and a conflict is a question that --noconfirm
        answers with no: every update of a system that has snap-pac would fail."""
        self.assertNotIn("snap-pac", self.words("depends"))
        self.assertNotRegex(self.recipe(), r"(?m)^\s*(conflicts|replaces|provides)\+?=")

    def test_the_hooks_run_for_every_change_and_never_stop_pacman(self):
        for name, (when, word) in self.HOOKS.items():
            hook = self.read("packages", "tools", "hooks", name)
            for line in ("Type = Package", "Operation = Install", "Operation = Upgrade", "Operation = Remove", "Target = *",
                         f"When = {when}", f"Exec = /usr/bin/labyrinth-snapshot {word}"):
                self.assertIn("\n" + line + "\n", hook, f"{name}: {line}")
            self.assertNotIn("\nAbortOnFail", hook)
            self.assertIn(f'install -Dm644 "$_src/hooks/{name}" "$pkgdir/usr/share/libalpm/hooks/{name}"\n', self.recipe())
        self.assertIn("\nNeedsTargets", self.read("packages", "tools", "hooks", "zz-snapshot-labyrinth.hook"))
        # after what may stop pacman; the second one once the start-up images are signed
        self.assertEqual(sorted(["01-labyrinth-package-hold.hook", "05-labyrinth-snapshot.hook", "15-labyrinth-kernel-modules-save.hook"])[1],
                         "05-labyrinth-snapshot.hook")
        self.assertEqual(sorted(["zz-sbctl.hook", "zz-snapshot-labyrinth.hook", "zzz-labyrinth-kernel-modules-sign.hook"])[1],
                         "zz-snapshot-labyrinth.hook")

    def test_the_scriptlet_switches_snap_pac_off_and_on_again(self):
        script = self.read("packages", "pkgbuilds", "labyrinth-tools", "labyrinth-tools.install")
        parts = {name: script.partition(f"\n{name}() {{\n")[2].partition("\n}")[0] for name in ("post_install", "post_upgrade", "pre_remove")}
        self.assertIn("  usr/bin/labyrinth-snapshot take-over || true", parts["post_install"])
        self.assertIn("  post_install ", parts["post_upgrade"])
        self.assertIn("  usr/bin/labyrinth-snapshot leave || true", parts["pre_remove"])

    def test_the_hook_has_the_config_it_snapshots_and_rollback_reads_its_kind(self):
        self.assertRegex(self.read("packages", "tools", "src", "bootfinish.rs"),
                         r'"snapper",\s*"--no-dbus",\s*"-c",\s*"root",\s*"create-config",\s*"/"')
        self.assertIn('says(n, "type") == "pre"', self.read("packages", "tools", "src", "rollback.rs"))


class SudoOnEveryInstall(unittest.TestCase):
    """LAB-135: every install has `sudo`, from labyrinth-sudo-rs (docs/RUST_BASE.md), not only run0. [labyrinth] is the last
    repository (decided 2026-12-02), so its replaces never reach a package an earlier repository has by name: the image's
    list must name it. Reads the files only."""

    def read(self, *parts):
        with open(os.path.join(ROOT, *parts), encoding="utf-8") as f:
            return f.read()

    def test_the_image_lists_it_and_not_arch_s_sudo(self):
        for name in ("packages.base", "packages.x86_64"):
            listed = [l for l in self.read("profile", name).split("\n") if l and not l.startswith("#")]
            self.assertIn("labyrinth-sudo-rs", listed, name)
            self.assertNotIn("sudo", listed, f"{name}: Arch's sudo conflicts with it")

    def test_the_iso_build_makes_it(self):
        # the ISO's local repository leaves out what NOT_ON_THE_ISO names; a package the list names must not be there
        build = self.read("packages", "publish-repo", "src", "build.rs")
        skipped = re.search(r'pub const NOT_ON_THE_ISO: &str =\s*"([^"]*)";', build).group(1).split()
        self.assertNotIn("labyrinth-sudo-rs", skipped)

    def test_it_stands_in_for_sudo(self):
        # what depends on sudo (base-devel, the agent tools' visudo) is met by it, and it takes Arch's sudo's place
        recipe = self.read("packages", "pkgbuilds", "labyrinth-sudo-rs", "PKGBUILD")
        for key in ("provides", "conflicts", "replaces"):
            m = re.search(rf"(?m)^{key}=\(([^)]*)\)", recipe)
            self.assertIsNotNone(m, key)
            self.assertIn("sudo", shlex.split(m.group(1)), key)

    def test_nothing_the_install_runs_removes_it(self):
        # the install's clean-up takes only the live medium's own rule (sudoers.d/00-live-nopasswd): no other sudo file (the
        # sudoers, its folder, /etc/pam.d/sudo) and never the package; the drivers' clean-up names none of them
        expected = {"install_cleanup.rs": {"/etc/sudoers.d/00-live-nopasswd"}, "hardware.rs": set(), "gpu.rs": set(),
                    "bootfinish.rs": set()}
        for name, named in expected.items():
            source = self.read("packages", "tools", "src", name)
            self.assertEqual(set(re.findall(r'"([^"\n]*sudo[^"\n]*)"', source)), named, name)
        with open(COMPONENTS, encoding="utf-8") as f:
            for c in json.load(f)["components"]:
                self.assertNotIn("labyrinth-sudo-rs", json.dumps(c), c["id"])
                self.assertNotIn('"sudo"', json.dumps(c), c["id"])
        # the browsers not chosen are removed with their packages (install-system's browser_plan, which keeps no base package)
        with open(CATALOG, encoding="utf-8") as f:
            for b in json.load(f)["browsers"]:
                self.assertNotIn("labyrinth-sudo-rs", json.dumps(b), b.get("id"))
                self.assertNotIn('"sudo"', json.dumps(b), b.get("id"))


class RustCoreutilsOnEveryInstall(unittest.TestCase):
    """LAB-148: every install has the Rust coreutils from labyrinth-coreutils-rs (docs/RUST_BASE.md), as LAB-40 decided on
    2026-12-02. [labyrinth] is the last repository, so its replaces never reach coreutils, which [core] has by name: the
    image's list must name it. Reads the files only."""

    def read(self, *parts):
        with open(os.path.join(ROOT, *parts), encoding="utf-8") as f:
            return f.read()

    def test_the_image_lists_it_and_not_gnu_s(self):
        for name in ("packages.base", "packages.x86_64"):
            listed = [l for l in self.read("profile", name).split("\n") if l and not l.startswith("#")]
            self.assertIn("labyrinth-coreutils-rs", listed, name)
            self.assertNotIn("coreutils", listed, f"{name}: GNU coreutils conflicts with it")

    def test_the_iso_build_makes_it(self):
        build = self.read("packages", "publish-repo", "src", "build.rs")
        skipped = re.search(r'pub const NOT_ON_THE_ISO: &str =\s*"([^"]*)";', build).group(1).split()
        self.assertNotIn("labyrinth-coreutils-rs", skipped)

    def test_it_stands_in_for_coreutils(self):
        # base depends on coreutils: in the image's one transaction the provide meets it, so GNU's is not pulled in
        recipe = self.read("packages", "pkgbuilds", "labyrinth-coreutils-rs", "PKGBUILD")
        for key in ("provides", "conflicts", "replaces"):
            m = re.search(rf"(?m)^{key}=\(([^)]*)\)", recipe)
            self.assertIsNotNone(m, key)
            self.assertIn("coreutils", shlex.split(m.group(1)), key)

    def test_nothing_the_install_runs_removes_it(self):
        # the install's clean-up, its last steps and the drivers' clean-up name no coreutils package; no component or browser
        # lists one (the browsers not chosen are removed with their packages, by install-system's browser_plan)
        for name in ("install_cleanup.rs", "hardware.rs", "gpu.rs", "bootfinish.rs"):
            source = self.read("packages", "tools", "src", name)
            self.assertEqual(re.findall(r'"([^"\n]*coreutils[^"\n]*)"', source), [], name)
        with open(COMPONENTS, encoding="utf-8") as f:
            for c in json.load(f)["components"]:
                self.assertNotIn("coreutils", json.dumps(c), c["id"])
        with open(CATALOG, encoding="utf-8") as f:
            for b in json.load(f)["browsers"]:
                self.assertNotIn("coreutils", json.dumps(b), b.get("id"))


if __name__ == "__main__":
    unittest.main()
