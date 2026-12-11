#!/usr/bin/env python3
"""LAB-94: every profile of the apparmor package that would enforce is loaded in complain mode on Labyrinth, from a link named
like it in /etc/apparmor.d/force-complain (labyrinth-system-files), unless Labyrinth's list of enforcing profiles in
labyrinth-selfcheck (ENFORCE_ALLOWED, packages/tools/src/selfcheck/apparmor.rs) names it.

The profiles are read from the apparmor package itself: LABYRINTH_APPARMOR_PKG=FILE.pkg.tar.zst, else the one pacman would
install (from its cache, else downloaded from its mirror), checked against the sync database's checksum.

apparmor_parser looks for /etc/apparmor.d/force-complain/NAME for each profile file NAME it loads and then marks the whole file
complain (parser_main.c, AppArmor 4.1.8); the kernel puts every profile of such a file in complain mode, an unconfined one too
(policy_unpack.c, FORCE_COMPLAIN_FLAG). So a link on a file of only unconfined profiles would make them log everything, and
a file with both kinds would lose its unconfined ones: both fail here.
Run: python3 tests/test_apparmor_profiles.py"""

import hashlib
import os
import re
import shutil
import subprocess
import tempfile
import unittest
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LINKS = ROOT / "profile" / "airootfs" / "etc" / "apparmor.d" / "force-complain"
SELFCHECK = ROOT / "packages" / "tools" / "src" / "selfcheck" / "apparmor.rs"

# the file names apparmor_parser skips in a folder of profiles (libapparmor's _aa_is_blacklisted)
SKIPPED = (".dpkg-new", ".dpkg-old", ".dpkg-dist", ".dpkg-bak", ".dpkg-remove", ".pacsave", ".pacnew", ".rpmnew", ".rpmsave",
           ".orig", ".rej", "~")
MODES = ("enforce", "complain", "kill", "unconfined", "prompt", "default_allow")
ENFORCING = {"enforce", "kill", "prompt"}
# the apparmor version the links were last made for. Arch moves first and CachyOS follows: against an older package (the
# ISO's, until CachyOS catches up) a link to a profile only the newer one has is allowed, as apparmor_parser looks a link up
# only for a profile file it loads, so such a link does nothing until that file arrives
LINKS_FOR = "5.0.2"
# against an older package, a link on a file that does not enforce there is allowed when that file is complain only (the
# link changes nothing) or named here: ipa_verify (FreeIPA's checker, not installed by default) is unconfined in 4.1.8 and
# enforcing in 5.0.2, and complain mode allows what it logs
OLDER_UNCONFINED = {"ipa_verify"}
# a profile or hat: `profile NAME ...`, `hat NAME ...`, `^NAME ...` or `/path ...` (`@{var}...`), its line ending in {
HEADER = re.compile(r"^(?:(?:profile|hat)\s+(?P<a>\S+)|\^(?P<b>\S+)|(?P<c>/\S*|@\{\S*))(?P<rest>.*)\{$")


def modes(text):
    """The profiles of a profile file as (full name, mode); no mode flag is enforce, for a child profile too (the parser's
    MODE_UNSPECIFIED, packed as enforce)."""
    out, stack = [], []
    for raw in text.splitlines():
        line = raw.strip()
        if line.startswith("#") and not re.match(r"#include\b", line):
            continue
        line = re.sub(r"\s+#(?!include).*$", "", line).strip()
        if not line:
            continue
        net = line.count("{") - line.count("}")
        if net > 0:
            m = HEADER.match(line)
            if m:
                name = m.group("a") or m.group("b") or m.group("c")
                flags = re.search(r"flags\s*=\s*\(([^)]*)\)", m.group("rest"))
                mode = next((f for f in re.split(r"[\s,]+", flags.group(1)) if f in MODES), "enforce") if flags else "enforce"
                parent = next((p for p in reversed(stack) if p), None)
                full = f"{parent}//{name}" if parent else name
                out.append((full, mode))
                stack.append(full)
            else:
                stack.append(None)  # a block that is not a profile (a conditional, a rule block)
            stack.extend([None] * (net - 1))
        elif net < 0:
            del stack[net:]
    return out


def run(argv):
    return subprocess.run(argv, check=True, capture_output=True, text=True).stdout


def fetch_package(tmp):
    """The apparmor package file: the given one, else pacman's, checked against its sync database."""
    given = os.environ.get("LABYRINTH_APPARMOR_PKG")
    if given:
        return Path(given)
    repo, version, name, url = run(["pacman", "-Sddp", "--print-format", "%r %v %f %l", "apparmor"]).split()
    db = Path(run(["pacman-conf", "DBPath"]).strip()) / "sync" / f"{repo}.db"
    desc = run(["bsdtar", "-xOf", str(db), f"apparmor-{version}/desc"]).split("\n")
    want = desc[desc.index("%SHA256SUM%") + 1]
    cached = [Path(c) / name for c in run(["pacman-conf", "CacheDir"]).split()]
    pkg = next((p for p in cached if p.is_file()), None)
    if pkg is None:
        pkg = Path(tmp) / name
        with urllib.request.urlopen(url, timeout=60) as r, open(pkg, "wb") as f:
            shutil.copyfileobj(r, f)
    got = hashlib.sha256(pkg.read_bytes()).hexdigest()
    if got != want:
        raise AssertionError(f"{pkg}: sha256 {got}, the sync database says {want}")
    return pkg


def allowed():
    src = SELFCHECK.read_text(encoding="utf-8")
    m = re.search(r"pub const ENFORCE_ALLOWED: &\[&str\] = &\[(.*?)\];", src, re.S)
    if not m:
        raise AssertionError(f"no ENFORCE_ALLOWED in {SELFCHECK}")
    return re.findall(r'"([^"]+)"', m.group(1))


def on_list(name, names):
    return any(name == a or name.startswith(a + "//") for a in names)


class TheParse(unittest.TestCase):
    def test_modes_of_profiles_children_and_hats(self):
        text = """# a comment with a { brace
abi <abi/4.0>,
#include <tunables/global>
profile ping /{,usr/}bin/ping flags=(complain) {
  /{,usr/}bin/ping mixr,
}
/usr/sbin/avahi-daemon {
  ^hat flags=(unconfined) {
  }
  profile kmod {
    if defined @{X} {
    }
  }
}
profile vivaldi /opt/vivaldi/vivaldi-bin flags=(unconfined, attach_disconnected) {
  userns,
}
"""
        self.assertEqual(modes(text), [("ping", "complain"), ("/usr/sbin/avahi-daemon", "enforce"),
                                       ("/usr/sbin/avahi-daemon//hat", "unconfined"), ("/usr/sbin/avahi-daemon//kmod", "enforce"),
                                       ("vivaldi", "unconfined")])


class ForcedToComplain(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.mkdtemp(prefix="labyrinth-apparmor-")
        pkg = fetch_package(cls.tmp)
        out = Path(cls.tmp) / "pkg"
        out.mkdir()
        subprocess.run(["bsdtar", "-xf", str(pkg), "-C", str(out), "etc/apparmor.d"], check=True)
        d = out / "etc" / "apparmor.d"
        info = run(["bsdtar", "-xOf", str(pkg), ".PKGINFO"])
        cls.version = re.search(r"^pkgver = (\S+)", info, re.M).group(1).split("-")[0]
        cls.older = int(run(["vercmp", cls.version, LINKS_FOR]).strip()) < 0
        cls.files = {}
        for p in sorted(d.iterdir()):
            if p.is_dir() or p.name.startswith(".") or p.name == "README" or p.name.endswith(SKIPPED):
                continue
            cls.files[p.name] = modes(p.read_text(encoding="utf-8", errors="replace"))
        cls.enforcing = {n: ps for n, ps in cls.files.items() if any(m in ENFORCING for _, m in ps)}
        cls.links = {p.name: os.readlink(p) for p in LINKS.iterdir()} if LINKS.is_dir() else {}

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def test_the_package_s_profiles_were_read(self):
        self.assertGreater(len(self.files), 100, "the apparmor package brings about 145 profile files")
        self.assertEqual([n for n, ps in self.files.items() if not ps], [], "a profile file in which no profile was found")
        self.assertTrue(self.enforcing, "4.1.8 has some 65 enforcing files and 5.0.2 some 121 (ping, avahi-daemon, unix-chkpwd, ...)")

    def test_every_enforcing_profile_is_forced_to_complain_or_on_labyrinth_s_list(self):
        names = allowed()
        missing = sorted(f for f, ps in self.enforcing.items()
                         if f not in self.links and not all(on_list(n, names) for n, m in ps if m in ENFORCING))
        self.assertEqual(missing, [], "enforcing profile files with no link in profile/airootfs/etc/apparmor.d/force-complain")

    def test_each_link_is_named_like_an_enforcing_profile_file_and_points_at_it(self):
        self.assertEqual({n: t for n, t in self.links.items() if t != f"../{n}"}, {}, "a link points at ../NAME")
        links = {n for n in self.links if n in self.files or not self.older}
        self.assertEqual(sorted(links - set(self.files)), [], "links to profiles the package no longer has")
        harmless = {n for n in links if self.older and n in self.files
                    and (all(m == "complain" for _, m in self.files[n]) or n in OLDER_UNCONFINED)}
        self.assertEqual(sorted(links - set(self.enforcing) - harmless), [],
                         "links on files that do not enforce: their unconfined profiles would turn into complain mode")

    def test_no_enforcing_file_also_holds_unconfined_profiles(self):
        mixed = {f: ps for f, ps in self.enforcing.items() if any(m in ("unconfined", "default_allow") for _, m in ps)}
        self.assertEqual(mixed, {}, "forcing such a file would put its unconfined profiles in complain mode too")

    def test_the_links_come_with_labyrinth_system_files(self):
        packaged = set(run([str(ROOT / "scripts" / "system-files.sh")]).split())
        self.assertEqual(sorted(f"/etc/apparmor.d/force-complain/{n}" for n in self.links
                                if f"/etc/apparmor.d/force-complain/{n}" not in packaged), [])


if __name__ == "__main__":
    unittest.main()
