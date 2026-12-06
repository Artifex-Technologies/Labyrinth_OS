"""docs/AGORA_APPS.md lists what Agora offers on Labyrinth: every app of the catalog for this edition exactly once, Artifex's own
apps (Plugins aside) under "Artifex apps" and every other one under its catalog category, each with the names it installs; and,
at the end, every component no catalog entry offers. The test fails when the page and the catalog disagree.
Run: python tests/test_agora_apps_doc.py"""
import json
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SHARE = ROOT / "profile" / "airootfs" / "usr" / "share" / "labyrinth"
DOC = ROOT / "docs" / "AGORA_APPS.md"
ARTIFEX = "Artifex apps"
COMPONENTS_ONLY = "Components without their own Agora entry"
ROW = re.compile(r"^\| \*\*(?P<name>[^*]+)\*\* \| (?P<what>[^|]+) \| (?P<install>[^|]+) \|")


def for_labyrinth(app):
    """Agora shows an entry on Labyrinth when it names no edition or names labyrinth."""
    editions = app.get("editions") or []
    return not editions or "labyrinth" in editions


def installs(app):
    """What the page must show in the Install cell: the packages, or the component's id."""
    source = app["source"]
    if source["type"] == "component":
        return [f"`{source['id']}` (component)"]
    suffix = " (AUR)" if source["type"] == "aur" else ""
    return [f"`{p}`{suffix}" for p in source["packages"]]


def doc_rows():
    """Each table row of the page: (section heading, name, install cell)."""
    rows, section = [], None
    for line in DOC.read_text().splitlines():
        if line.startswith("## "):
            section = line[3:].strip()
        m = ROW.match(line)
        if m:
            rows.append((section, m["name"].strip(), m["install"].strip()))
    return rows


class AgoraAppsDoc(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        catalog = json.loads((SHARE / "agora" / "catalog.json").read_text())
        cls.apps = catalog["apps"]
        cls.ours = [a for a in cls.apps if for_labyrinth(a)]
        cls.components = json.loads((SHARE / "components.json").read_text())["components"]
        cls.rows = doc_rows()

    def expected_section(self, app):
        if app.get("publisher") == "Artifex Technologies" and app["category"] != "Plugins":
            return ARTIFEX
        return app["category"]

    def test_every_app_once_in_its_section(self):
        listed = {}
        for section, name, install in self.rows:
            if section != COMPONENTS_ONLY:
                listed.setdefault(name, []).append((section, install))
        for app in self.ours:
            with self.subTest(app=app["id"]):
                places = listed.get(app["name"], [])
                self.assertEqual(len(places), 1, f"{app['name']} is listed {len(places)} times")
                section, install = places[0]
                self.assertEqual(section, self.expected_section(app))
                for want in installs(app):
                    self.assertIn(want, install)

    def test_nothing_else_listed(self):
        names = {a["name"] for a in self.ours}
        others = {a["name"] for a in self.apps if not for_labyrinth(a)}
        for section, name, _ in self.rows:
            if section == COMPONENTS_ONLY:
                continue
            with self.subTest(name=name):
                self.assertNotIn(name, others, "an app of another edition")
                self.assertIn(name, names, "not in the catalog")

    def test_sections_in_catalog_order(self):
        order = []
        for app in self.apps:
            if app["category"] not in order:
                order.append(app["category"])
        headings = [line[3:].strip() for line in DOC.read_text().splitlines() if line.startswith("## ")]
        self.assertEqual(headings, [ARTIFEX, *order, COMPONENTS_ONLY])

    def test_components_without_an_entry(self):
        offered = {a["source"]["id"] for a in self.apps if a["source"]["type"] == "component"}
        # A component only another edition's entry offers is that edition's: it is not on this page at all.
        want = {c["id"] for c in self.components if c["id"] not in offered}
        got = {}
        for section, name, install in self.rows:
            if section == COMPONENTS_ONLY:
                m = re.fullmatch(r"`([^`]+)` \(component\)", install)
                self.assertIsNotNone(m, f"{name}: the Install cell names one component")
                got[m[1]] = name
        self.assertEqual(set(got), want)
        by_id = {c["id"]: c for c in self.components}
        for cid, name in got.items():
            self.assertEqual(name, by_id[cid]["name"])


if __name__ == "__main__":
    unittest.main()
