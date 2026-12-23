#!/usr/bin/env python3
"""labyrinth-hibernated's packaged files (LAB-207; the program is packages/tools/src/hibernated.rs, its tests are Rust): polkit lets the
person at the computer run it as root without a password, so its action may name this one program and give nobody else anything;
the package brings both; docs/CONTRACTS.md says what the program prints.
Run: python tests/test_hibernated.py"""

import re
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TOOLS = ROOT / "packages" / "tools"
POLICY = "org.labyrinth.hibernated.policy"
RECIPE = (ROOT / "packages" / "pkgbuilds" / "labyrinth-tools" / "PKGBUILD").read_text(encoding="utf-8")


class Hibernated(unittest.TestCase):
    def test_the_action_is_for_the_active_session_and_this_program_only(self):
        actions = ET.parse(TOOLS / "polkit" / POLICY).getroot().findall("action")
        self.assertEqual([a.get("id") for a in actions], ["org.labyrinth.hibernated"])
        defaults = {d.tag: d.text for d in actions[0].find("defaults")}
        self.assertEqual(defaults, {"allow_any": "no", "allow_inactive": "no", "allow_active": "yes"})
        notes = {a.get("key"): a.text for a in actions[0].findall("annotate")}
        self.assertEqual(notes, {"org.freedesktop.policykit.exec.path": "/usr/bin/labyrinth-hibernated"})

    def test_the_package_brings_the_program_and_its_action(self):
        programs = re.search(r"\n  for b in (.*?); do\n", RECIPE, re.S).group(1).split()
        self.assertIn("labyrinth-hibernated", programs)
        self.assertIn(f'install -Dm644 "$_src/polkit/{POLICY}" "$pkgdir/usr/share/polkit-1/actions/{POLICY}"\n', RECIPE)

    def test_the_contract_and_the_help_name_every_answer(self):
        source = (TOOLS / "src" / "hibernated.rs").read_text(encoding="utf-8")
        words = re.findall(r'Answer::\w+(?:\(why\))? => \("(\w+)"', source)
        self.assertEqual(words, ["none", "image", "unknown", "other"])
        contract = (ROOT / "docs" / "CONTRACTS.md").read_text(encoding="utf-8")
        contract = contract.split("(`labyrinth-hibernated`)\n", 1)[1].split("\n## ", 1)[0]
        help_text = (TOOLS / "src" / "doc" / "labyrinth-hibernated.txt").read_text(encoding="utf-8")
        for word in words:
            self.assertIn(f"`{word}`", contract)
            self.assertIn(f"\n  {word} ", help_text)


if __name__ == "__main__":
    unittest.main()
