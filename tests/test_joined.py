"""profile/joined.txt (LAB-188): a system installed earlier gets a package that joined the base list only by its line there, which
`labyrinth-apps joined` (packages/tools/src/apps/joined.rs) reads. Every name of profile/packages.base is therefore one that
1.0.0 had (tests/packages-1.0.0.txt) or has a line. Run: python tests/test_joined.py"""
import os
import re
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
YGG = Path(os.environ.get("YGGDRASIL_DIR", ROOT.parent / "Yggdrasil"))
TOOLS = ROOT / "packages" / "pkgbuilds" / "labyrinth-tools"


def lines(*path):
    text = ROOT.joinpath(*path).read_text(encoding="utf-8")
    return [l for l in text.splitlines() if l.strip() and not l.startswith("#")]


def joined():
    """(date, name, earlier names, reason or None) of each line."""
    out = []
    for l in lines("profile", "joined.txt"):
        words, colon, reason = l.partition(":")
        date, name, *earlier = words.split()
        out.append((date, name, earlier, reason.strip() if colon else None))
    return out


class Joined(unittest.TestCase):
    def test_every_base_package_is_one_of_1_0_0_or_has_a_line(self):
        base, first = lines("profile", "packages.base"), lines("tests", "packages-1.0.0.txt")
        names = [name for _, name, _, _ in joined()]
        self.assertEqual(sorted(set(base) - set(first) - set(names)), [],
                         "joined packages.base without a line in profile/joined.txt: the systems installed before never get it")
        self.assertEqual(sorted((set(first) | set(names)) - set(base)), [],
                         "left packages.base: its line in profile/joined.txt (or tests/packages-1.0.0.txt) goes too")
        self.assertEqual(sorted(set(first) & set(names)), [], "on every system since 1.0.0: it did not join later")
        self.assertEqual(len(names), len(set(names)), "one line per package")

    def test_a_line_is_a_date_names_and_perhaps_a_reason(self):
        dates = [date for date, _, _, _ in joined()]
        self.assertEqual(dates, sorted(dates), "in the order they joined")
        for date, name, earlier, reason in joined():
            self.assertRegex(date, r"^20\d\d-[01]\d-[0-3]\d$", name)
            for n in [name, *earlier]:
                self.assertRegex(n, r"^[a-z0-9@_+][a-z0-9@._+-]*$", name)
            if reason is not None:
                self.assertGreater(len(reason.split()), 3, f"{name}: the reason in words")

    def test_the_earlier_names_are_what_the_package_replaces(self):
        """A removal under an earlier name counts too, so a package an update brings lists every name its recipe replaces."""
        for _, name, earlier, reason in joined():
            recipes = [d / "packages" / "pkgbuilds" / name / "PKGBUILD" for d in (ROOT, YGG)]
            for recipe in (r for r in recipes if r.exists() and reason is None):
                found = re.search(r"(?m)^replaces=\(([^)]*)\)", recipe.read_text(encoding="utf-8"))
                self.assertEqual(sorted(earlier), sorted(re.findall(r"'([^']+)'", found[1]) if found else []), name)

    def test_labyrinth_tools_brings_the_list_and_agoras_key(self):
        """Not labyrinth-system-files: a system as old as 1.0.0 does not have that package."""
        recipe = (TOOLS / "PKGBUILD").read_text(encoding="utf-8")
        self.assertIn('_joined="$startdir/../../../profile/joined.txt"\n', recipe)
        self.assertIn('install -Dm644 "$_joined" "$pkgdir/usr/share/labyrinth/joined"\n', recipe)
        source = (ROOT / "packages" / "tools" / "src" / "apps" / "joined.rs").read_text(encoding="utf-8")
        self.assertIn('"/usr/share/labyrinth/joined"', source)
        conf = "integrations/labyrinth-tools.conf"
        self.assertIn(f'install -Dm644 "$_src/{conf}" "$pkgdir/usr/share/yggdrasil/{conf}"\n', recipe)
        self.assertEqual(lines("packages", "tools", conf), ["kind = packages", "joined = /usr/bin/labyrinth-apps joined"])
        # the desktop takes the first file of the kind, by name, for everything else about Labyrinth's software
        self.assertLess("labyrinth-packages", Path(conf).stem)

    def test_a_policy_file_1_0_0_left_does_not_stop_labyrinth_distress(self):
        """pacman refuses a package over a file no package owns, and with it the whole install it is part of."""
        with tempfile.TemporaryDirectory() as root:
            policy = Path(root, "usr/share/polkit-1/actions/org.labyrinth.distress.policy")
            program = Path(root, "usr/bin/labyrinth-distress")
            for f in (policy, program):
                f.parent.mkdir(parents=True)
                f.touch()

            def update():
                script = f'. "{TOOLS / "labyrinth-tools.install"}"; post_upgrade 1.0.0-2 1.0.0-1'
                subprocess.run(["bash", "-c", script], cwd=root, check=True, stderr=subprocess.DEVNULL)

            update()
            self.assertTrue(policy.exists(), "labyrinth-distress is installed: the file is its own")
            program.unlink()
            update()
            self.assertFalse(policy.exists())


if __name__ == "__main__":
    unittest.main()
