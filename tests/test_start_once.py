#!/usr/bin/env python3
"""labyrinth-start-once's packaged files (the program is packages/tools/src/boot_keeper/once.rs, its tests are Rust): polkit lets the
person at the computer have the list and take a choice back without a password, and nothing else; the package brings both; Settings
finds the program in the recovery file; docs/CONTRACTS.md and the help name every key of the answer.
Run: python tests/test_start_once.py"""

import re
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TOOLS = ROOT / "packages" / "tools"
POLICY = "org.labyrinth.start-once.policy"
PROGRAM = "/usr/bin/labyrinth-start-once"
RECIPE = (ROOT / "packages" / "pkgbuilds" / "labyrinth-tools" / "PKGBUILD").read_text(encoding="utf-8")
RECOVERY = ROOT / "profile" / "airootfs" / "usr" / "share" / "yggdrasil" / "integrations" / "labyrinth-recovery.conf"


class StartOnce(unittest.TestCase):
    def test_only_the_list_and_the_way_back_go_without_a_password_and_only_at_the_computer(self):
        actions = {a.get("id"): a for a in ET.parse(TOOLS / "polkit" / POLICY).getroot().findall("action")}
        self.assertEqual(set(actions), {"org.labyrinth.start-once", "org.labyrinth.start-once.list", "org.labyrinth.start-once.cancel"})
        words = {"org.labyrinth.start-once": "set", "org.labyrinth.start-once.list": "list", "org.labyrinth.start-once.cancel": "cancel"}
        source = (TOOLS / "src" / "boot_keeper" / "once.rs").read_text(encoding="utf-8")
        for name, action in actions.items():
            defaults = {d.tag: d.text for d in action.find("defaults")}
            notes = {a.get("key"): a.text for a in action.findall("annotate")}
            self.assertEqual(notes.pop("org.freedesktop.policykit.exec.path"), PROGRAM)
            # (without a word of its own an action fits every call of the program, and pkexec takes whichever it finds first)
            self.assertEqual(notes, {"org.freedesktop.policykit.exec.argv1": words[name]})
            self.assertRegex(source, rf'\n        \["{words[name]}"(, n)?\]')
            if name == "org.labyrinth.start-once":
                self.assertEqual(defaults, {"allow_any": "auth_admin", "allow_inactive": "auth_admin", "allow_active": "auth_admin_keep"})
            else:
                inactive = "yes" if words[name] == "cancel" else "no"
                self.assertEqual(defaults, {"allow_any": "no", "allow_inactive": inactive, "allow_active": "yes"})

    def test_each_word_fits_one_action_and_any_other_call_fits_none(self):
        """As pkexec 128 looks for it: the program's path, and the first word when the action names one. It looks at no further word, so
        the program itself refuses those (`a_call_with_any_other_words_does_nothing` in once.rs' tests)."""
        prefix = "org.freedesktop.policykit.exec."
        actions = ET.parse(TOOLS / "polkit" / POLICY).getroot().findall("action")
        notes = {a.get("id"): {n.get("key").removeprefix(prefix): n.text for n in a.findall("annotate")} for a in actions}

        def fits(*words):
            first = words[0] if words else None
            return [name for name, n in notes.items() if n["path"] == PROGRAM and n.get("argv1", first) == first]

        for words, action in [(["list"], ".list"), (["cancel"], ".cancel"), (["set", "7"], "")]:
            self.assertEqual(fits(*words), ["org.labyrinth.start-once" + action])
        for words in [[], ["7"], ["--grub"], ["-h"], [""], ["List"], ["list "]]:
            self.assertEqual(fits(*words), [], words)

    def test_the_package_brings_the_program_and_its_actions(self):
        programs = re.search(r"\n  for b in (.*?); do\n", RECIPE, re.S).group(1).split()
        self.assertIn("labyrinth-start-once", programs)
        self.assertIn(f'install -Dm644 "$_src/polkit/{POLICY}" "$pkgdir/usr/share/polkit-1/actions/{POLICY}"\n', RECIPE)

    def test_settings_finds_it(self):
        self.assertIn(f"\nstart_once = {PROGRAM}\n", RECOVERY.read_text(encoding="utf-8"))

    def test_the_recovery_file_names_the_word_that_the_keeper_writes(self):
        word = re.search(r'format!\("([\w.]+)=\{\}Z"', (TOOLS / "src" / "boot_keeper.rs").read_text(encoding="utf-8")).group(1)
        self.assertIn(f"\ntaken = {word}\n", RECOVERY.read_text(encoding="utf-8"))

    def test_the_contract_and_the_help_name_every_key(self):
        source = (TOOLS / "src" / "boot_keeper" / "once.rs").read_text(encoding="utf-8")
        keys = re.findall(r'"(\w+)": ', re.search(r'json!\(\{ ("points".*?) \}\)', source).group(1))
        self.assertEqual(keys, ["points", "why", "chosen", "password"])
        contract = (ROOT / "docs" / "CONTRACTS.md").read_text(encoding="utf-8")
        contract = contract.split("(`labyrinth-start-once`)\n", 1)[1].split("\n## ", 1)[0]
        help_text = (TOOLS / "src" / "doc" / "labyrinth-start-once.txt").read_text(encoding="utf-8")
        for key in keys:
            self.assertIn(f"`{key}`", contract)
            self.assertIn(f"\n  {key} ", help_text)


if __name__ == "__main__":
    unittest.main()
