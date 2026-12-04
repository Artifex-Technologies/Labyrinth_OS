"""Tests for Labyrinth's side of the installer: its integration file (labyrinth-installer.conf), the browser and optional-part
lists, and labyrinth-first-components. The install program itself is Yggdrasil's yggdrasil-install-system (since 2026-11-07;
its own tests are in Yggdrasil's packages/install-system); most tests that run it load the Python script it replaced, which
Yggdrasil kept for a rollback until 2026-11-15, from git, so they need a Yggdrasil checkout with that commit next to this
repository (or YGGDRASIL_DIR) and are skipped without one. TheInstallProgram runs the Rust program itself on Labyrinth's lists
(a cargo build, so only when asked: LABYRINTH_INSTALL_PROGRAM_TEST=1). python tests/test_install_system.py"""
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import types
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
AIROOTFS = os.path.join(ROOT, "profile", "airootfs")
CONF = os.path.join(AIROOTFS, "usr", "share", "yggdrasil", "integrations", "labyrinth-installer.conf")
YGG = os.environ.get("YGGDRASIL_DIR") or os.path.join(os.path.dirname(ROOT), "Yggdrasil")
# the Python script its Rust port (packages/install-system) replaced on 2026-11-11; the two do the same (Yggdrasil's
# packages/install-system/parity/compare.py), and the script can be loaded here. Yggdrasil kept it for a rollback until
# 2026-11-15; it comes from git, the last commit that had it (CI fetches that commit into its shallow clone).
YGG_REV = "f9c76a5b6af82198f91b242a4460628d41770599"
TOOL = "packages/installer/helpers/python/install-system"
inst = None
try:
    source = subprocess.run(["git", "-C", YGG, "show", f"{YGG_REV}:{TOOL}"], capture_output=True, check=True).stdout
except (OSError, subprocess.CalledProcessError):
    source = None
if source:
    inst = types.ModuleType("install_system")
    sys.modules["install_system"] = inst
    exec(compile(source, TOOL, "exec"), inst.__dict__)
# labyrinth-tools' Rust program (the image runs /usr/bin/labyrinth-first-components)
FIRST = os.path.join(ROOT, "packages", "tools", "src", "first_components.rs")
needs_program = unittest.skipUnless(inst, f"no Yggdrasil checkout with commit {YGG_REV[:7]} at {YGG}")
# the Rust program's test that takes an OS's own lists (Yggdrasil 1218f5a; install-system reads base_packages since 4494c38)
INSTALL_PROGRAM = os.path.join(YGG, "packages", "install-system")
OWN_LISTS_TEST = "an_os_s_own_lists_never_take_its_base_system"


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
        # the menu's look comes from the last checks (after their settings and os-prober), not as a third menu (LAB-66)
        self.assertNotIn("boot_menu_theme", c)
        bootfinish = open(os.path.join(ROOT, "packages", "tools", "src", "bootfinish.rs")).read()
        self.assertIn("/usr/bin/labyrinth-grub-theme", bootfinish)
        self.assertRegex(pkgbuild, r"\blabyrinth-grub-theme\b")
        for key in ("browsers", "extras", "components"):
            self.assertTrue(os.path.isfile(AIROOTFS + c[key]), f"{key}: {c[key]} is on the medium")
        self.assertIn("nvidia_drm.modeset=1", c["kernel_options"].split())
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

    def test_the_first_login_list_is_where_labyrinth_first_components_reads_it(self):
        first = open(FIRST).read()
        self.assertIn(conf_values()["first_login"], first)
        # its unit starts only while the list is there
        unit = open(os.path.join(ROOT, "packages", "tools", "units", "user", "labyrinth-first-components.service")).read()
        self.assertIn("ConditionPathExists=" + conf_values()["first_login"] + "\n", unit)

    def test_the_installed_system_offers_the_same_device_list(self):
        # the installer integration is removed from the installed system (labyrinth-install-cleanup); the packages one stays and
        # names the same files for Yggdrasil's device offers
        packages = conf_values(os.path.join(AIROOTFS, "usr", "share", "yggdrasil", "integrations", "labyrinth-packages.conf"))
        c = conf_values()
        self.assertEqual(packages["devices"], c["extras"])
        self.assertEqual(packages["first_login"], c["first_login"])
        self.assertEqual(packages["components"], c["components"])

    @needs_program
    def test_labyrinth_installs_as_it_did_with_its_own_program(self):
        inst.configure(conf_values(), {"NAME": "Labyrinth OS", "ID": "labyrinth"})
        try:
            self.assertEqual(inst.SFS, "/run/archiso/bootmnt/labyrinth/x86_64/airootfs.sfs", "profiledef.sh's install_dir")
            self.assertEqual((inst.TARGET, inst.MAPPER), ("/mnt/labyrinth-install", "labyrinth-root"))
            self.assertEqual(inst.GRUB_DEFAULTS["GRUB_DISTRIBUTOR"], "Labyrinth")
            self.assertIn("openrazer", inst.GROUPS)
            self.assertEqual(inst.check_plan({"disk": "/dev/vda", "mode": "erase", "user": {"name": "A", "login": "sarina", "password": "x"},
                                              "hostname": "x", "timezone": "UTC", "locale": "en_US.UTF-8", "keymap": "us"}),
                             "that account name is taken by the system")
        finally:
            inst.configure({}, {})

    @needs_program
    def test_the_live_account_is_the_one_the_installer_knows(self):
        # the install hands a saved network only the live account could use (permissions=user:live:;) to the new account: the
        # live medium's account must be the one it looks for
        sysusers = open(os.path.join(AIROOTFS, "etc", "sysusers.d", "live.conf")).read().splitlines()
        self.assertEqual([l.split()[1] for l in sysusers if l.startswith("u ")], [inst.LIVE_USER])
        self.assertIn(inst.LIVE_USER, inst.RESERVED)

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


@unittest.skipUnless(os.environ.get("LABYRINTH_INSTALL_PROGRAM_TEST") == "1", "builds Yggdrasil's install program: LABYRINTH_INSTALL_PROGRAM_TEST=1")
class TheInstallProgram(unittest.TestCase):
    def test_a_part_left_off_never_takes_a_base_package(self):
        """LAB-92: the install program (Yggdrasil's Rust one, not the replaced script the other tests load) with Labyrinth's
        optional parts, components and base list, as labyrinth-installer.conf names them (base_packages): every part left off
        with all of their packages installed, the install removes the parts' own packages and no base package (CI's rust job;
        release-check.sh without quick)."""
        with open(os.path.join(INSTALL_PROGRAM, "tests", "install.rs")) as f:
            self.assertIn(f"fn {OWN_LISTS_TEST}()", f.read(), f"Yggdrasil at {YGG} predates the test (1218f5a or later)")
        c = conf_values()
        with tempfile.TemporaryDirectory() as root:
            # each list where the integration file says it is: the medium's own, and the base list where
            # labyrinth-system-files puts it
            for key, src in (("extras", AIROOTFS + c["extras"]), ("components", AIROOTFS + c["components"]),
                             ("base_packages", os.path.join(ROOT, "profile", "packages.base"))):
                os.makedirs(os.path.dirname(root + c[key]), exist_ok=True)
                shutil.copy(src, root + c[key])
            env = dict(os.environ, YGGDRASIL_INSTALL_OS_CONF=CONF, YGGDRASIL_INSTALL_OS_ROOT=root)
            env.setdefault("CARGO_BUILD_JOBS", "4")

            def run(env):
                return subprocess.run(["cargo", "test", "--quiet", "--test", "install", OWN_LISTS_TEST, "--", "--exact"],
                                      cwd=INSTALL_PROGRAM, env=env, capture_output=True, text=True)

            # the test passes at once without its two variables: with the lists not where it is told, it must fail
            missing = run(dict(env, YGGDRASIL_INSTALL_OS_ROOT=os.path.join(root, "nowhere")))
            self.assertNotEqual(missing.returncode, 0, missing.stdout + missing.stderr)
            r = run(env)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("1 passed", r.stdout)


@needs_program
class Browsers(unittest.TestCase):
    def setUp(self):
        self.cat = inst.browser_catalog(CATALOG)

    def test_the_offered_browsers_are_the_linux_ones(self):
        ids = [b["id"] for b in self.cat]
        self.assertEqual(ids, ["vivaldi", "firefox", "brave", "librewolf", "mullvad-browser", "waterfox"])
        self.assertEqual([b["id"] for b in self.cat if b.get("chosen")], ["vivaldi"], "Vivaldi is chosen to start with")
        for b in self.cat:
            self.assertTrue(b.get("packages") or b.get("flatpak"), b["id"])
            self.assertTrue(b.get("desktop"), b["id"])
        self.assertEqual(inst.browser_catalog("/nonexistent.json"), [])

    def test_a_choice_removes_the_others_and_installs_its_own(self):
        p = inst.browser_plan(self.cat, ["librewolf", "brave"])
        self.assertIn("vivaldi", p["remove"])
        self.assertIn("vivaldi-ffmpeg-codecs", p["remove"])
        self.assertIn("firefox", p["remove"])
        self.assertEqual(p["install"], ["brave-bin", "librewolf"])
        self.assertEqual(p["flatpaks"], [], "no browser on the list comes from Flathub")
        none = inst.browser_plan(self.cat, [])
        self.assertEqual((none["install"], none["flatpaks"]), ([], []))
        self.assertIn("vivaldi", none["remove"])

    def test_the_plan_names_known_browsers_only(self):
        base = {"disk": "/dev/vda", "mode": "erase", "encrypt": False, "user": {"name": "A", "login": "a", "password": "longenough"},
                "hostname": "x", "timezone": "UTC", "locale": "en_US.UTF-8", "keymap": "us"}
        old = inst.BROWSERS_FILE
        inst.BROWSERS_FILE = CATALOG
        try:
            self.assertIsNone(inst.check_plan(base), "no browsers key: the medium's browsers stay")
            self.assertIsNone(inst.check_plan(dict(base, browsers=["brave", "firefox"], default_browser="firefox")))
            self.assertIsNone(inst.check_plan(dict(base, browsers=[])))
            self.assertEqual(inst.check_plan(dict(base, browsers=["duckduckgo"])), "unknown browser chosen")
            self.assertEqual(inst.check_plan(dict(base, browsers="vivaldi")), "unknown browser chosen")
            self.assertEqual(inst.check_plan(dict(base, browsers=["brave"], default_browser="vivaldi")), "the default browser must be one of those chosen")
        finally:
            inst.BROWSERS_FILE = old

    def test_the_default_browser_opens_links_and_sits_in_the_dock(self):
        mime = "# comment\n[Default Applications]\nx-scheme-handler/http=vivaldi-stable.desktop\ntext/html=vivaldi-stable.desktop\nvideo/mp4=yggdrasil-player.desktop\n"
        out = inst.mimeapps_with_browser(mime, "librewolf.desktop")
        self.assertIn("x-scheme-handler/http=librewolf.desktop", out)
        self.assertIn("x-scheme-handler/https=librewolf.desktop", out, "a missing key is added")
        self.assertIn("video/mp4=yggdrasil-player.desktop", out)
        self.assertNotIn("vivaldi", out)
        self.assertIn("text/html=x.desktop", inst.mimeapps_with_browser("", "x.desktop"))
        dock = "# pins\nminos\nvivaldi-stable\nfirefox\nsteam\n"
        ids = {"vivaldi-stable", "firefox", "librewolf"}
        self.assertEqual(inst.dock_with_browser(dock, ids, "librewolf"), "# pins\nminos\nlibrewolf\nsteam\n")
        self.assertEqual(inst.dock_with_browser(dock, ids, None), "# pins\nminos\nsteam\n")


EXTRAS = os.path.join(ROOT, "profile", "airootfs", "usr", "share", "labyrinth", "installer-extras.json")
COMPONENTS = os.path.join(ROOT, "profile", "airootfs", "usr", "share", "labyrinth", "components.json")


@needs_program
class Extras(unittest.TestCase):
    def setUp(self):
        self.cat = inst.extras_catalog(EXTRAS)
        self.comps = inst.components(COMPONENTS)

    def test_sarina_and_heimdall_are_offered_as_components(self):
        ai = [e for e in self.cat if e.get("group") == "AI and security"]
        self.assertEqual([e["id"] for e in ai], ["sarina", "heimdall"])
        for e in self.cat:
            self.assertTrue(e["components"] and all(c in self.comps for c in e["components"]), e["id"])
            self.assertFalse(e.get("chosen"), "never chosen outright: only when the medium carries it or the device is plugged in")
        for e in ai:
            self.assertTrue(e.get("chosen_if_exists", "").startswith("/usr/bin/"), e["id"])
        self.assertEqual(inst.extras_catalog("/nonexistent.json"), [])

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
                                 "xbox-controllers": "gamepad", "hp-printers": "printer", "firmware-updates": None},
                         "a Corsair fan controller is no keyboard, a HyperX mouse (HP's id) no printer, a webcam no mouse")
        mice = next(e for e in devices if e["id"] == "gaming-mice")["chosen_if_usb"]
        self.assertTrue({"046d", "1038", "1e7d", "0b05", "258a:0036"} <= set(mice), "libratbag's makers")
        # nothing of it is on the medium, so choosing it queues it for the first login (online)
        p = inst.extras_plan(self.cat, ["razer"], self.comps, set())
        self.assertEqual(p["queue"], ["razer"])
        razer = self.comps["razer"]["packages"]
        self.assertTrue({"dkms", "linux-cachyos-headers", "linux-cachyos-lts-headers"} <= set(razer), "a driver built on the machine brings what it needs")

    def test_laptop_software_is_online_and_ticked_by_the_hardware(self):
        laptop = {e["id"]: e for e in self.cat if e.get("group") == "This laptop"}
        self.assertEqual(set(laptop), {"fingerprint", "thermald", "on-screen-keyboard"})
        with open(os.path.join(ROOT, "profile", "packages.x86_64"), encoding="utf-8") as f:
            iso = set(f.read().split())
        for e in laptop.values():
            self.assertNotIn("chosen_if_exists", e, "laptop software is never on the medium")
            for c in e["components"]:
                self.assertFalse(set(self.comps[c].get("packages", []) + self.comps[c].get("aur", [])) & iso, c)
        # the fingerprint readers libfprint drives, by exact device: Synaptics (06cb) and Goodix (27c6) also make readers it cannot
        fp = laptop["fingerprint"]["chosen_if_usb"]
        self.assertTrue(all(re.fullmatch(r"[0-9a-f]{4}:[0-9a-f]{4}", v) for v in fp), "vendor:product, lowercase hex")
        self.assertEqual(len(fp), len(set(fp)))
        self.assertIn("06cb:00fc", fp)
        self.assertNotIn("06cb:00a2", fp, "a Synaptics reader on libfprint's unsupported list")
        self.assertEqual(laptop["thermald"]["chosen_if_machine"],
                         {"cpu_vendor": "GenuineIntel", "battery": True, "absent": "/sys/devices/platform/thinkpad_acpi/dytc_lapmode"},
                         "Intel laptops, except ThinkPads whose firmware runs the cooling (thermald stops there by design)")
        self.assertEqual(self.comps["thermald"]["enable_system"], ["thermald.service"])
        self.assertEqual(laptop["on-screen-keyboard"]["chosen_if_machine"], {"tablet_switch": True})
        self.assertEqual(self.comps["on-screen-keyboard"]["aur"], ["wvkbd"])
        self.assertFalse(self.comps["fingerprint"].get("enable_system") or self.comps["fingerprint"].get("after_install"),
                         "installing fprintd changes nothing in PAM: fingerprint sign-in is the owner's switch in Settings")
        p = inst.extras_plan(self.cat, ["fingerprint", "thermald", "on-screen-keyboard"], self.comps, set())
        self.assertEqual(p["queue"], ["fingerprint", "thermald", "on-screen-keyboard"], "all at the first login, online")

    def test_on_the_medium_kept_or_removed_otherwise_left_for_the_first_login(self):
        everything = {"sarina-git", "heimdall-git", "clamav"}
        p = inst.extras_plan(self.cat, ["heimdall"], self.comps, everything)
        self.assertEqual((p["remove"], p["keep"], p["queue"]), (["sarina-git"], ["heimdall"], []))
        p = inst.extras_plan(self.cat, ["sarina", "heimdall"], self.comps, set())
        self.assertEqual((p["remove"], p["keep"], p["queue"]), ([], [], ["sarina", "heimdall"]), "an end-user medium: both at the first login")
        p = inst.extras_plan(self.cat, [], self.comps, {"heimdall-git"})
        self.assertEqual((p["remove"], p["keep"], p["queue"]), (["heimdall-git"], [], []))

    def test_unticking_the_screen_reader_keeps_what_sarina_needs(self):
        """LAB-80: eSpeak NG is the screen reader's voice and gives Sarina's spoken replies their phonemes (sarina-git's
        optional dependency). On the everything medium, with the screen reader unticked and Sarina ticked, the install
        removes Orca and the rest but keeps it."""
        with open(os.path.join(ROOT, "profile", "packages.x86_64"), encoding="utf-8") as f:
            medium = set(f.read().split())
        reader = set(self.comps["accessibility"]["packages"])
        self.assertIn("espeak-ng", self.comps["sarina"]["packages"])
        self.assertTrue(reader | {"sarina-git"} <= medium, "both on the everything medium")
        p = inst.extras_plan(self.cat, ["sarina"], self.comps, medium)
        self.assertIn("sarina", p["keep"])
        self.assertEqual(set(p["remove"]) & reader, reader - {"espeak-ng"})
        p = inst.extras_plan(self.cat, [], self.comps, medium)
        self.assertTrue(reader <= set(p["remove"]), "neither ticked: it goes with the screen reader")
        p = inst.extras_plan(self.cat, ["sarina", "accessibility"], self.comps, medium)
        self.assertFalse(set(p["remove"]) & reader)

    def test_the_plan_names_known_parts_only(self):
        base = {"disk": "/dev/vda", "mode": "erase", "encrypt": False, "user": {"name": "A", "login": "a", "password": "longenough"},
                "hostname": "x", "timezone": "UTC", "locale": "en_US.UTF-8", "keymap": "us"}
        old = inst.EXTRAS_FILE
        inst.EXTRAS_FILE = EXTRAS
        try:
            self.assertIsNone(inst.check_plan(dict(base, extras=["sarina"])))
            self.assertIsNone(inst.check_plan(dict(base, extras=[])))
            self.assertEqual(inst.check_plan(dict(base, extras=["not-a-part"])), "unknown optional part chosen")
            self.assertEqual(inst.check_plan(dict(base, extras="sarina")), "unknown optional part chosen")
        finally:
            inst.EXTRAS_FILE = old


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
        """The drop-ins an installed system keeps (on the medium, and the two the clean-up writes) only look for archiso's hook
        to leave the live image alone; none adds one. The presets are mkinitcpio's own (test_install_cleanup.sh)."""
        names = "|".join(self.HOOKS)
        adds = re.compile(rf"HOOKS(\+?=\(|\[[^\]]*\]=)[^)\n]*\b({names})\b")
        conf_d = os.path.join(AIROOTFS, "etc", "mkinitcpio.conf.d")
        kept = [os.path.join(conf_d, n) for n in sorted(os.listdir(conf_d)) if n != "archiso.conf"]
        kept += [os.path.join(ROOT, "packages", "tools", "src", "text", n)
                 for n in ("labyrinth-resume.conf", "labyrinth-snapshot-overlay.conf")]
        self.assertGreaterEqual(len(kept), 4)
        for p in kept:
            self.assertNotRegex(self.read(p), adds, p)
        self.assertRegex(self.read(conf_d, "archiso.conf"), adds, "the pattern finds the live image's own line")



class MemoryTester(unittest.TestCase):
    """LAB-82: installed systems keep memtest86+-efi, and GRUB's "Memory Tester" entry is there from the first start: the
    installer integration names the package in boot_files_from_medium, so Yggdrasil's install program copies its .efi files
    from the medium's /boot/memtest86+ (where mkarchiso puts them; it empties the image's /boot) into the new system's /boot,
    checked against the package's record, before the boot menu is written. Reads the files only."""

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


if __name__ == "__main__":
    unittest.main()
