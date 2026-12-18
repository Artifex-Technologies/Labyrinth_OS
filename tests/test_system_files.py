#!/usr/bin/env python3
"""labyrinth-system-files owns the ISO's own files (scripts/system-files.sh, profile/not-packaged.txt), so that an update
refreshes them on an installed system. A file it owns that another recipe also ships would stop mkarchiso's pacstrap and
the package's install ("exists in filesystem"); a rule in the list that matches nothing is a leftover."""

import fnmatch
import os
import subprocess
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
YGG = Path(os.environ.get("YGGDRASIL_DIR", ROOT.parent / "Yggdrasil"))
AIROOTFS = ROOT / "profile" / "airootfs"
OWN = ROOT / "packages" / "pkgbuilds" / "labyrinth-system-files"


def listed(kind=None):
    args = [str(ROOT / "scripts" / "system-files.sh")] + ([kind] if kind else [])
    return subprocess.run(args, check=True, capture_output=True, text=True).stdout.split()


def rules():
    lines = (ROOT / "profile" / "not-packaged.txt").read_text(encoding="utf-8").splitlines()
    return [l.strip() for l in lines if l.strip() and not l.strip().startswith("#")]


def every_file():
    return sorted("/" + str(p.relative_to(AIROOTFS)) for p in AIROOTFS.rglob("*") if p.is_file() or p.is_symlink())


class SystemFiles(unittest.TestCase):
    def test_what_it_owns_and_what_it_leaves(self):
        packaged = listed()
        for f in ("/usr/share/labyrinth/agora/catalog.json", "/usr/share/labyrinth/components.json",
                  "/usr/share/yggdrasil/integrations/labyrinth-security.conf", "/etc/yggdrasil/dock",
                  "/etc/security/limits.d/20-labyrinth-nice.conf"):
            self.assertIn(f, packaged)
        for f in ("/etc/greetd/live.toml", "/etc/sudoers.d/00-live-nopasswd", "/usr/share/yggdrasil/integrations/labyrinth-installer.conf",
                  "/etc/pacman.conf", "/etc/os-release", "/usr/share/polkit-1/actions/org.labyrinth.distress.policy"):
            self.assertNotIn(f, packaged)
        self.assertFalse([f for f in packaged if f.startswith("/home/")], "nothing in a home folder")
        self.assertEqual(listed("recipes"), ["/usr/share/polkit-1/actions/org.labyrinth.distress.policy"])

    def test_the_base_list_is_where_labyrinth_apps_and_the_installer_read_it(self):
        # LAB-91: removing a component (labyrinth-apps, the installer's optional parts) never takes a base package
        recipe = (OWN / "PKGBUILD").read_text(encoding="utf-8")
        self.assertIn('_base="$startdir/../../../profile/packages.base"', recipe)
        self.assertIn('install -Dm644 -- "$_base" "$pkgdir/usr/share/labyrinth/packages.base"', recipe)
        self.assertIn('_version "$startdir" "$_src" "$_base"', recipe, "a change to the list raises the build number")
        apps = (ROOT / "packages" / "tools" / "src" / "apps.rs").read_text(encoding="utf-8")
        self.assertIn('"/usr/share/labyrinth/packages.base"', apps)
        conf = (AIROOTFS / "usr" / "share" / "yggdrasil" / "integrations" / "labyrinth-installer.conf").read_text(encoding="utf-8")
        self.assertIn("\nbase_packages = /usr/share/labyrinth/packages.base\n", conf)
        self.assertFalse((AIROOTFS / "usr" / "share" / "labyrinth" / "packages.base").exists(), "one list: profile/packages.base")

    def test_sessions_may_go_back_to_normal_priority_never_above(self):
        # RLIMIT_NICE 20 for every sign-in (pam_limits): nice down to 0, never below; Yggdrasil's Task Manager relies on it
        conf = AIROOTFS / "etc" / "security" / "limits.d" / "20-labyrinth-nice.conf"
        lines = [l.split() for l in conf.read_text(encoding="utf-8").splitlines() if l.strip() and not l.lstrip().startswith("#")]
        self.assertEqual(lines, [["*", "-", "nice", "0"]])

    def test_the_recovery_file_names_what_settings_and_safe_mode_run(self):
        # Yggdrasil's Settings > Restore points (docs/INTEGRATIONS.md, recovery) shows run0 commands for `rollback` and the
        # boot menu's older versions for `boot_menu`; both must be what labyrinth-tools and its keeper really do
        conf = (AIROOTFS / "usr" / "share" / "yggdrasil" / "integrations" / "labyrinth-recovery.conf").read_text(encoding="utf-8")
        keys = dict(l.split("=", 1) for l in conf.splitlines() if l.strip() and not l.lstrip().startswith("#"))
        keys = {k.strip(): v.split(" #")[0].strip() for k, v in keys.items()}
        self.assertEqual(keys["kind"], "recovery")
        self.assertEqual(keys["undo_update"], "/usr/bin/labyrinth-rollback last-update")
        self.assertEqual(keys["rollback"], "/usr/bin/labyrinth-rollback")
        tools = ROOT / "packages" / "tools"
        self.assertIn('name = "labyrinth-rollback"', (tools / "Cargo.toml").read_text(encoding="utf-8"))
        rollback = (tools / "src" / "rollback.rs").read_text(encoding="utf-8")
        for word in ('"list"', '"undo"', '"last-update"'):
            self.assertIn(word, rollback, f"labyrinth-rollback takes {word}")
        keeper = (tools / "src" / "boot_keeper.rs").read_text(encoding="utf-8")
        self.assertIn("const KEEP: usize = 2;", keeper)
        self.assertTrue(keys["boot_menu"].startswith("the two newest restore points from before an update"), keys["boot_menu"])
        self.assertIn("the fresh install", keys["boot_menu"])
        self.assertIn("/usr/share/yggdrasil/integrations/labyrinth-recovery.conf", listed(), "an update brings it to every install")

    def test_every_rule_still_matches_a_file(self):
        files = every_file()
        stale = [r for r in rules() if not fnmatch.filter(files, r.removeprefix("recipe:"))]
        self.assertEqual(stale, [], "a rule in profile/not-packaged.txt for a file that is gone")

    def test_no_other_recipe_ships_a_file_it_owns(self):
        recipes = [p for d in (ROOT / "packages" / "pkgbuilds", AIROOTFS / "usr" / "share" / "labyrinth" / "pkgbuilds", YGG / "packages" / "pkgbuilds")
                   for p in sorted(d.glob("*/PKGBUILD")) if p.parent != OWN]
        texts = {p: p.read_text(encoding="utf-8") for p in recipes}
        both = [f"{f} ({p.parent.name})" for f in listed() for p, t in texts.items() if f in t]
        self.assertEqual(both, [], "mark it recipe: in profile/not-packaged.txt, or take it out of the other recipe")


if __name__ == "__main__":
    unittest.main()
