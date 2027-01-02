"""Versions (docs/VERSIONING.md): the helper every recipe uses (scripts/package-version.sh), its copies, the recipes that use it,
the system version in os-release, the os-release update in labyrinth-tools and scripts/release.sh.
Run: python tests/test_package_version.py"""
import os
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
YGG = Path(os.environ.get("YGGDRASIL_DIR", ROOT.parent / "Yggdrasil"))
HELPER = ROOT / "scripts" / "package-version.sh"
STORE = ROOT / "profile" / "airootfs" / "usr" / "share" / "labyrinth" / "pkgbuilds"
# data whose date is its version (the keys it holds, the dictionaries' snapshot)
DATED = {"labyrinth-keyring", "yggdrasil-spell-packs"}
# someone else's release built from its pinned source: the upstream version, pkgrel counts our rebuilds of it (the fonts:
# Settings > Appearance > Fonts, docs/PACKAGE_REPO.md)
UPSTREAM = {"yara-x", "disktree", "bolttorrent", "labyrinth-boot-stub", "labyrinth-sudo-rs", "labyrinth-coreutils-rs", "labyrinth-findutils-rs", "labyrinth-diffutils-rs", "ttf-atkinson-hyperlegible-next",
            "ttf-atkinson-hyperlegible-mono", "ttf-lexend", "otf-opendyslexic", "otf-opendyslexic-mono"}
ENV = dict(os.environ, GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@example.invalid", GIT_COMMITTER_NAME="t",
           GIT_COMMITTER_EMAIL="t@example.invalid", GIT_CONFIG_GLOBAL="/dev/null", GIT_CONFIG_NOSYSTEM="1")


def block(text):
    m = re.search(r"^# --- package version \(scripts/package-version.sh\) ---$.*?^# --- end of package version ---$", text, re.M | re.S)
    return m.group(0) if m else None


def recipes():
    dirs = [ROOT / "packages" / "pkgbuilds", STORE] + ([YGG / "packages" / "pkgbuilds"] if YGG.is_dir() else [])
    return [p for d in dirs for p in sorted(d.glob("*/PKGBUILD"))]


def sh(cmd, cwd=None):
    return subprocess.run(cmd, cwd=cwd, env=ENV, check=True, capture_output=True, text=True).stdout.strip()


class Recipes(unittest.TestCase):
    def test_the_copies_of_the_helper_are_the_same(self):
        canon = block(HELPER.read_text())
        self.assertTrue(canon)
        copies = sorted(STORE.glob("*/PKGBUILD")) + ([YGG / "scripts" / "package-version.sh"] if YGG.is_dir() else [])
        for p in copies:
            self.assertEqual(block(p.read_text()), canon, f"{p}: copy the lines between the markers from {HELPER}")

    def test_every_recipe_works_out_its_version(self):
        for p in recipes():
            t = p.read_text()
            name = p.parent.name
            if name in DATED or name in UPSTREAM:
                self.assertNotIn("_version ", t, name)
                continue
            self.assertRegex(t, r"(?m)^_version ", f"{name}: no _version line (docs/VERSIONING.md)")
            self.assertNotRegex(t, r"\.r%s|rev-list --count HEAD\)", f"{name}: the old commit-count version")
            if re.search(r"(?m)^pkgver\(\)", t):
                # a recipe that builds a clone: once the clone is there, for the parent (prepare) and makepkg's pkgver step
                for fn in ("pkgver", "prepare"):
                    body = re.search(rf"(?ms)^{fn}\(\) \{{\n(.*?)^\}}", t)
                    self.assertTrue(body and "_version " in body.group(1), f"{name}: {fn}() does not call _version")
                self.assertIn('_version "$(_srcdir)/', t, f"{name}: the clone for the packaging step")

    def test_the_version_line_names_every_folder_a_recipe_builds_from(self):
        for p in recipes():
            t = p.read_text()
            line = re.search(r'(?m)^_version "\$startdir".*$', t)
            if not line:
                continue
            for var, _ in re.findall(r'(?m)^(_[a-z_]+)="\$startdir/(\.\./\.\./[^"]+)"$', t):
                self.assertIn(f'"${var}"', line.group(0), f"{p.parent.name}: {var} is not on its _version line")

    def test_the_static_lines_start_at_one(self):
        for p in recipes():
            if p.parent.name in DATED or p.parent.name in UPSTREAM:
                continue
            t = p.read_text()
            self.assertRegex(t, r"(?m)^pkgver=1\.0\.0$", p.parent.name)
            self.assertRegex(t, r"(?m)^pkgrel=1$", p.parent.name)

    def test_an_upstream_release_is_pinned(self):
        for name in sorted(UPSTREAM):
            t = (ROOT / "packages" / "pkgbuilds" / name / "PKGBUILD").read_text()
            # a font's own version has two parts (Version 2.001), a new systemd's one (263)
            self.assertRegex(t, r"(?m)^pkgver=\d+(\.\d+){0,2}$", name)
            self.assertRegex(t, r"(?m)^pkgrel=[1-9]\d*$", name)
            sources = re.search(r"(?ms)^source=\((.*?)\)$", t).group(1)
            sums = re.search(r"(?ms)^sha256sums=\((.*?)\)$", t)
            self.assertTrue(sums, f"{name}: no sha256sums")
            sums = sums.group(1).split()
            self.assertEqual(len(sums), len(re.findall(r"""(?:'[^']*'|"[^"]*")""", sources)), f"{name}: one checksum per source")
            for s in sums:
                self.assertRegex(s, r"^'[0-9a-f]{64}'$", f"{name}: the source's checksum is pinned")
            self.assertNotIn("git+", t, f"{name}: a release tarball, not a moving branch")
            # a file from a repository: at a fixed commit, never a branch
            for url in re.findall(r"https://raw\.githubusercontent\.com/[^\s\"']+", t):
                self.assertRegex(url, r"^https://raw\.githubusercontent\.com/[^/]+/[^/]+/(\$_commit|[0-9a-f]{40})/", f"{name}: {url}")
            if "$_commit" in t:
                self.assertRegex(t, r"(?m)^_commit=[0-9a-f]{40}$", f"{name}: the commit is a full hash")


class FontScriptlets(unittest.TestCase):
    """The font recipes' scriptlet: the system's font caches made again only when fontconfig does not list the font once its
    files are in (a stale cache: Yggdrasil's docs/APPS_SETTINGS.md). Run with stand-ins for fc-list and fc-cache."""

    FONTS = sorted(n for n in UPSTREAM if n.startswith(("ttf-", "otf-")))

    def run_scriptlet(self, name, fc_list_code):
        tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, tmp)
        bin_dir = tmp / "bin"
        bin_dir.mkdir()
        log = tmp / "log"
        if fc_list_code is not None:
            (bin_dir / "fc-list").write_text(f'#!/bin/sh\necho "fc-list $*" >> "{log}"\nexit {fc_list_code}\n')
            (bin_dir / "fc-cache").write_text(f'#!/bin/sh\necho "fc-cache $*" >> "{log}"\n')
            for f in bin_dir.iterdir():
                f.chmod(0o755)
        script = ROOT / "packages" / "pkgbuilds" / name / f"{name}.install"
        r = subprocess.run(["/bin/bash", "-c", f'. "{script}"; post_install; post_upgrade'], env={"PATH": str(bin_dir)},
                           capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, f"{name}: {r.stderr}")
        return log.read_text().splitlines() if log.exists() else []

    def test_each_font_recipe_has_it_for_its_own_family(self):
        for name in self.FONTS:
            t = (ROOT / "packages" / "pkgbuilds" / name / "PKGBUILD").read_text()
            self.assertRegex(t, r"(?m)^install=\$pkgname\.install$", name)
            family = re.findall(r"grep -qx '([^']+)'", t)
            self.assertTrue(family, f"{name}: check() names the family")
            script = (ROOT / "packages" / "pkgbuilds" / name / f"{name}.install").read_text()
            self.assertIn(f"_family='{family[0]}'", script, name)

    def test_the_caches_are_made_again_only_when_the_font_is_not_listed(self):
        for name in self.FONTS:
            listed = self.run_scriptlet(name, 0)
            self.assertEqual(len(listed), 2, f"{name}: {listed}")
            self.assertTrue(all(line.startswith("fc-list -q ") for line in listed), f"{name}: {listed}")
            stale = self.run_scriptlet(name, 1)
            self.assertEqual(stale.count("fc-cache -fs /usr/share/fonts"), 2, f"{name}: {stale}")
            self.assertEqual(self.run_scriptlet(name, None), [], f"{name}: no fontconfig, nothing run")


class Helper(unittest.TestCase):
    """_version against two small repositories: A (the source, with a release) and B (a recipe in another repository)."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp)
        a, b = self.tmp / "A", self.tmp / "B"
        for d in ("packages/x", "packages/y", "packages/z", "pkgbuilds/px"):
            (a / d).mkdir(parents=True)
        (b / "r").mkdir(parents=True)
        sh(["git", "init", "-q", str(a)]); sh(["git", "init", "-q", str(b)])
        (a / "packages/x/Cargo.toml").write_text('[dependencies]\nyy = { path = "../y" }\n# zz = { path = "../z" }\n')
        for f in ("packages/y/f", "packages/z/f", "pkgbuilds/px/PKGBUILD"):
            (a / f).write_text("a\n")
        self.commit(a, "before the first release")
        (a / "VERSION").write_text("1.0.0\n")
        self.commit(a, "release")
        for f in ("packages/y/f", "packages/z/f", "pkgbuilds/px/PKGBUILD"):
            (a / f).write_text("b\n")
            self.commit(a, f)
        (b / "r" / "PKGBUILD").write_text("a\n")
        self.commit(b, "recipe")

    def commit(self, repo, msg):
        sh(["git", "-C", str(repo), "add", "-A"])
        sh(["git", "-C", str(repo), "commit", "-qm", msg])

    def version(self, startdir, *args):
        q = " ".join(f"'{a}'" for a in args)
        return sh(["bash", "-c", f". '{HELPER}'; pkgver=keep; pkgrel=0; startdir='{startdir}'; _version {q}; echo \"$pkgver-$pkgrel\""],
                  cwd=self.tmp)

    def test_folders_their_crates_and_the_recipe(self):
        own = self.tmp / "A/pkgbuilds/px"
        # y (a path dependency of x; z is only in a comment) and the recipe: 1 + 2
        self.assertEqual(self.version(own, "A", str(self.tmp / "A/packages/x")), "1.0.0-3")
        self.assertEqual(self.version(own, "A", "packages/x"), "1.0.0-3", "paths from the repository's top")
        self.assertEqual(self.version(own, "A"), "1.0.0-4", "no folder: the whole repository")

    def test_a_recipe_in_another_repository_counts_by_date(self):
        self.assertEqual(self.version(self.tmp / "B/r", "A"), "1.0.0-5")
        self.assertEqual(self.version(self.tmp / "B/r", "A", "packages/z"), "1.0.0-3")

    def test_an_apps_own_recipe_built_from_a_clone_is_not_counted_twice(self):
        sh(["git", "clone", "-q", str(self.tmp / "A"), str(self.tmp / "C")])
        self.assertEqual(self.version(self.tmp / "A/pkgbuilds/px", "C"), "1.0.0-4")

    def test_a_release_starts_again_at_one(self):
        (self.tmp / "A/VERSION").write_text("1.1.0\n")
        self.commit(self.tmp / "A", "release 1.1.0")
        self.assertEqual(self.version(self.tmp / "A/pkgbuilds/px", "A", "packages/x"), "1.1.0-1")

    def test_no_clone_yet_leaves_the_recipe_alone(self):
        self.assertEqual(self.version(self.tmp, str(self.tmp / "missing")), "keep-0")

    def test_srcdir_before_makepkg_sets_it(self):
        r = self.tmp / "A/pkgbuilds/px"
        out = sh(["bash", "-c", f". '{HELPER}'; pkgname=p; startdir={r}; BUILDDIR={r}; _srcdir; BUILDDIR=/b; _srcdir; srcdir=/s; _srcdir"])
        self.assertEqual(out.split("\n"), [f"{r}/src", "/b/p/src", "/s"])


class SystemVersion(unittest.TestCase):
    def test_os_release_names_the_system_version(self):
        v = (ROOT / "VERSION").read_text().strip()
        self.assertRegex(v, r"^\d+\.\d+\.\d+$")
        osr = (ROOT / "profile/airootfs/etc/os-release").read_text()
        self.assertIn(f"\nVERSION_ID={v}\n", osr)
        self.assertIn(f'\nVERSION="{v[:-2] if v.endswith(".0") else v}"\n', osr)
        self.assertIn("\nID=labyrinth\n", osr)

    def test_labyrinth_tools_writes_it_on_an_update(self):
        # the writing itself is labyrinth-os-release's, tested in packages/tools/src/os_release.rs
        script = (ROOT / "packages/pkgbuilds/labyrinth-tools/labyrinth-tools.install").read_text()
        self.assertIn('usr/bin/labyrinth-os-release "$1"', script)
        self.assertIn("post_install \"$1\"", script)
        recipe = (ROOT / "packages/pkgbuilds/labyrinth-tools/PKGBUILD").read_text()
        self.assertIn("labyrinth-os-release", recipe.split("package()", 1)[1])


class Release(unittest.TestCase):
    """scripts/release.sh in a copy of the layout: Labyrinth_OS (its script and os-release), Yggdrasil and Heimdall."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.tmp)
        lab, ygg, hei = self.tmp / "Labyrinth_OS", self.tmp / "Yggdrasil", self.tmp / "Heimdall"
        (lab / "scripts").mkdir(parents=True)
        shutil.copy2(ROOT / "scripts/release.sh", lab / "scripts/release.sh")
        (lab / "profile/airootfs/etc").mkdir(parents=True)
        (lab / "profile/airootfs/etc/os-release").write_text('NAME="Labyrinth OS"\nVERSION="1.0"\nVERSION_ID=1.0.0\nID=labyrinth\n')
        for r in (lab, ygg, hei):
            r.mkdir(exist_ok=True)
            (r / "VERSION").write_text("1.0.0\n")
            sh(["git", "init", "-q", "-b", "main", str(r)])
            sh(["git", "-C", str(r), "add", "-A"])
            sh(["git", "-C", str(r), "commit", "-qm", "1.0.0"])
        self.lab, self.ygg, self.hei = lab, ygg, hei

    def release(self, *args, ok=True):
        p = subprocess.run([str(self.lab / "scripts/release.sh"), *args], env=dict(ENV, YGGDRASIL_DIR=str(self.ygg)),
                           capture_output=True, text=True)
        self.assertEqual(p.returncode == 0, ok, p.stdout + p.stderr)
        return p

    def test_an_app_release(self):
        self.release("heimdall", "minor")
        self.assertEqual((self.hei / "VERSION").read_text(), "1.1.0\n")
        self.assertEqual(sh(["git", "-C", str(self.hei), "describe", "--exact-match"]), "v1.1.0")
        self.assertEqual(sh(["git", "-C", str(self.hei), "status", "--porcelain"]), "")
        self.assertEqual((self.lab / "VERSION").read_text(), "1.0.0\n", "the system is not touched")

    def test_a_release_in_a_worktree(self):
        sh(["git", "-C", str(self.hei), "worktree", "add", "-q", "-b", "side", str(self.tmp / "Limbo")])
        self.release("limbo", "patch")
        self.assertEqual(sh(["git", "-C", str(self.tmp / "Limbo"), "describe", "--exact-match"]), "v1.0.1")

    def test_the_system_and_the_desktop_have_a_number_each(self):
        self.release("yggdrasil", "1.5.0")
        self.assertEqual(sh(["git", "-C", str(self.ygg), "describe", "--exact-match"]), "v1.5.0")
        self.assertEqual((self.lab / "VERSION").read_text(), "1.0.0\n", "the system is not touched")
        self.release("system", "patch")
        self.assertEqual((self.ygg / "VERSION").read_text(), "1.5.0\n", "nor is the desktop")
        self.assertEqual((self.lab / "VERSION").read_text(), "1.0.1\n")
        self.assertEqual(sh(["git", "-C", str(self.lab), "describe", "--exact-match"]), "v1.0.1")
        osr = (self.lab / "profile/airootfs/etc/os-release").read_text()
        self.assertIn('VERSION="1.0.1"\nVERSION_ID=1.0.1\n', osr)
        self.release("system", "1.1.0")
        self.assertIn('VERSION="1.1"\nVERSION_ID=1.1.0\n', (self.lab / "profile/airootfs/etc/os-release").read_text())

    def test_sarina_release_writes_version_and_its_tarball_recipe(self):
        sar = self.tmp / "Sarina"
        (sar / "packaging/arch").mkdir(parents=True)
        (sar / "rust/sarina").mkdir(parents=True)
        (sar / "VERSION").write_text("1.0.0\n")
        pb = sar / "packaging/arch/PKGBUILD"
        pb.write_text("pkgname=sarina\npkgver=1.0.0\npkgrel=3\n")
        cargo = sar / "rust/sarina/Cargo.toml"
        cargo.write_text('[package]\nname = "sarina"\nversion = "0.1.0"\n')
        sh(["git", "init", "-q", "-b", "main", str(sar)])
        sh(["git", "-C", str(sar), "add", "-A"])
        sh(["git", "-C", str(sar), "commit", "-qm", "1.0.0"])
        (sar / "VERSION").write_text("1.0.0\n# not committed\n")
        self.release("sarina", "patch", ok=False)
        self.assertEqual(pb.read_text(), "pkgname=sarina\npkgver=1.0.0\npkgrel=3\n", "nothing half done")
        sh(["git", "-C", str(sar), "checkout", "--", "VERSION"])
        self.release("sarina", "minor")
        self.assertEqual((sar / "VERSION").read_text(), "1.1.0\n")
        self.assertEqual(pb.read_text(), "pkgname=sarina\npkgver=1.1.0\npkgrel=1\n")
        self.assertEqual(cargo.read_text(), '[package]\nname = "sarina"\nversion = "0.1.0"\n', "the Rust side reads VERSION")
        self.assertEqual(sh(["git", "-C", str(sar), "describe", "--exact-match"]), "v1.1.0")
        self.assertEqual(sh(["git", "-C", str(sar), "status", "--porcelain"]), "", "both in the release commit")
        changed = sh(["git", "-C", str(sar), "show", "--name-only", "--format=", "HEAD"]).split()
        self.assertEqual(sorted(changed), ["VERSION", "packaging/arch/PKGBUILD"])

    def test_refuses_what_is_not_newer_or_not_a_version(self):
        for bad in ("1.0.0", "0.9.0", "1.1", "v1.1.0"):
            self.release("heimdall", bad, ok=False)
        self.release("nobody", "patch", ok=False)
        self.assertEqual((self.hei / "VERSION").read_text(), "1.0.0\n")
        osr = self.lab / "profile/airootfs/etc/os-release"
        osr.write_text(osr.read_text() + "# not committed\n")
        self.release("system", "patch", ok=False)
        self.assertEqual((self.lab / "VERSION").read_text(), "1.0.0\n", "nothing half done")

    def test_the_changes_are_those_that_are_in_the_package(self):
        def commit(file, title):
            (self.hei / file).parent.mkdir(exist_ok=True)
            (self.hei / file).write_text(title)
            sh(["git", "-C", str(self.hei), "add", "-A"])
            sh(["git", "-C", str(self.hei), "commit", "-qm", title])

        def said(*args):
            return [line.split() for line in self.release("changes", *args).stdout.splitlines()]

        commit("README.md", "a text")
        commit("tests/a.py", "a test")
        commit("src/a.rs", "A new feature")
        rows = {r[0]: r for r in said()}
        self.assertEqual([rows[p][-1] for p in ("system", "yggdrasil", "heimdall")], ["0", "0", "1"])
        self.assertNotIn("limbo", rows, "it is not beside this checkout")
        self.assertEqual([r[1:] for r in said("heimdall")], [["A", "new", "feature"]])
        self.release("heimdall", "minor")
        self.assertEqual(said("heimdall"), [], "a release starts again")
        self.release("changes", "nobody", ok=False)


if __name__ == "__main__":
    unittest.main()
