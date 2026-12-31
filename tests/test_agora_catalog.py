"""Checks on Labyrinth's catalog for Agora (the app store), which Agora reads through the packages integration.
Run: python tests/test_agora_catalog.py"""
import json
import os
import re
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SHARE = os.path.join(ROOT, "profile", "airootfs", "usr", "share")
CATALOG = json.load(open(os.path.join(SHARE, "labyrinth", "agora", "catalog.json")))
COMPONENTS = json.load(open(os.path.join(SHARE, "labyrinth", "components.json")))
APPS = CATALOG["apps"]


def listed_in(edition):
    return [a for a in APPS if not a.get("editions") or edition in a["editions"]]


class Catalog(unittest.TestCase):
    def test_every_app_has_a_category_and_featured_apps_exist(self):
        self.assertGreater(len(APPS), 50)
        for a in APPS:
            self.assertTrue(a.get("id") and a.get("name") and a.get("category") and a.get("subcategory"), a.get("id"))
        ids = {a["id"] for a in APPS}
        for f in CATALOG["featured"]:
            self.assertIn(f["id"], ids)

    def test_package_names_are_plain(self):
        plain = re.compile(r"^[A-Za-z0-9._+@-]+$")
        for a in APPS:
            src = a["source"]
            for name in src.get("packages", []) + [src.get("app", "x"), src.get("id", "x")]:
                self.assertRegex(name, plain, a["id"])

    def test_components_in_the_catalog_exist(self):
        known = {c["id"] for c in COMPONENTS["components"]}
        for a in APPS:
            if a["source"]["type"] == "component":
                self.assertIn(a["source"]["id"], known, a["id"])

    def test_apps_shown_as_included_are_in_the_base_system(self):
        # An entry marked "preinstalled" tells people it comes with Labyrinth OS and cannot be removed, so every package it
        # names must be in packages.base: on every install and every preset. An optional component can't be that, and
        # neither can an AUR build. (Limbo was "included" here for two months while it was still an optional component,
        # which the smaller presets left out: LAB-177.)
        base = set()
        for line in open(os.path.join(ROOT, "profile", "packages.base"), encoding="utf-8"):
            name = line.strip()
            if name and not name.startswith("#"):
                base.add(name)
        included = [a for a in listed_in("labyrinth") if a.get("preinstalled")]
        self.assertIn("limbo", {a["id"] for a in included})
        for a in included:
            src = a["source"]
            self.assertEqual(src["type"], "pacman", f"{a['id']} is shown as included but comes from a {src['type']}")
            self.assertTrue(src.get("packages"), a["id"])
            for name in src["packages"]:
                self.assertTrue(name in base, f"{a['id']} is shown as included but {name} is not in packages.base")

    def test_lykanos_only_apps_are_not_listed_in_labyrinth(self):
        lab, chy = listed_in("labyrinth"), listed_in("lykanos")
        self.assertFalse(any(a["id"] in ("ghidra", "wireshark") for a in lab))
        self.assertTrue(any(a["id"] == "ghidra" for a in chy) and any(a["id"] == "krita" for a in chy))
        for a in lab:
            text = (a.get("description", "") + " " + a.get("subtitle", "")).lower()
            self.assertNotIn("pentest", text, "nothing in the Labyrinth listing talks about penetration testing")

    def test_icon_addresses_are_https_and_pinned_to_a_commit_of_the_apps_own_repository(self):
        # Agora fetches icon_url only for an app that is neither installed nor on Flathub (Yggdrasil market/src/vendor.rs)
        pinned = re.compile(r"^https://raw\.githubusercontent\.com/([A-Za-z0-9-]+/[A-Za-z0-9._-]+)/[0-9a-f]{40}/[A-Za-z0-9._/-]+\.(png|svg)$")
        with_url = [a for a in APPS if "icon_url" in a]
        for a in with_url:
            m = pinned.match(a["icon_url"])
            self.assertTrue(m, a["id"])
            self.assertEqual(a.get("repo"), "https://github.com/" + m.group(1), a["id"] + ": the icon comes from the app's own repository")
        artcraft = [a["id"] for a in APPS if "artcraft" in a.get("tags", [])]
        self.assertEqual(len(artcraft), 20)
        self.assertTrue(all(a in {x["id"] for x in with_url} for a in artcraft), "every ArtCraft app names its icon")

    def test_an_app_that_records_its_users_says_so_before_it_is_installed(self):
        # Agora shows `caution` on the app's page and asks with it before the first install (Yggdrasil YGG-743)
        artcraft = next(a for a in APPS if a["id"] == "artcraft")
        for word in ("Microsoft Clarity", "does not ask", "online AI services"):
            self.assertIn(word, artcraft["caution"])
        self.assertIn("records how you use it", artcraft["subtitle"], "an older Agora does not know the key: the list says it too")
        for a in APPS:
            self.assertTrue(a.get("caution", "x").strip(), a["id"])

    def test_the_integration_points_at_this_catalog(self):
        conf = open(os.path.join(SHARE, "yggdrasil", "integrations", "labyrinth-packages.conf")).read()
        self.assertIn("catalog = /usr/share/labyrinth/agora/catalog.json", conf)
        self.assertIn("kind = packages", conf)

    def test_the_integration_names_the_list_the_publish_uploads(self):
        """Agora marks the updates that close a security hole by that list and its signature."""
        def text(*path):
            with open(os.path.join(ROOT, *path)) as f:
                return f.read()

        conf = text("profile", "airootfs", "usr", "share", "yggdrasil", "integrations", "labyrinth-packages.conf")
        name = re.search(r'pub const FILE: &str = "([^"]+)"', text("packages", "publish-repo", "src", "bulletins.rs")).group(1)
        server = re.search(r"\[labyrinth\][^\[]*?\nServer = (\S+)", text("profile", "airootfs", "etc", "pacman.conf")).group(1)
        self.assertIn(f"\nsecurity = {server}/{name}\n", conf)
        self.assertIn("\nsecurity_key = /usr/share/pacman/keyrings/labyrinth.gpg\n", conf)


if __name__ == "__main__":
    unittest.main()
