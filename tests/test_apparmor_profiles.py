#!/usr/bin/env python3
"""LAB-94: every profile of the apparmor package that would enforce is loaded in complain mode on Labyrinth, from a link named
like it in /etc/apparmor.d/force-complain (labyrinth-system-files), unless Labyrinth's list of enforcing profiles in
labyrinth-selfcheck (ENFORCE_ALLOWED, packages/tools/src/selfcheck/apparmor.rs) names it, or it is switched off.

LAB-100: a profile for a program Labyrinth does not bring is switched off, by a link named like it in /etc/apparmor.d/disable:
in complain mode it would refuse nothing, and compiling those profiles took most of apparmor.service's time at every start
(the parser never keeps a profile that a link puts in complain mode). scripts/build.sh runs OnTheImage on the image it made
(LABYRINTH_IMAGE_ROOT=ITS ROOT): there the programs of the switched-off profiles must be missing.

The profiles are read from the apparmor package itself: LABYRINTH_APPARMOR_PKG=FILE.pkg.tar.zst, else the one pacman would
install (from its cache, else downloaded from its mirror), checked against the sync database's checksum.

apparmor_parser looks for /etc/apparmor.d/force-complain/NAME for each profile file NAME it loads and then marks the whole file
complain (parser_main.c, AppArmor 4.1.8); the kernel puts every profile of such a file in complain mode, an unconfined one too
(policy_unpack.c, FORCE_COMPLAIN_FLAG). So a link on a file of only unconfined profiles would make them log everything, and
a file with both kinds would lose its unconfined ones: both fail here.
Run: python3 tests/test_apparmor_profiles.py"""

import glob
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
OFF = LINKS.parent / "disable"
# the finished root of an image (scripts/build.sh gives its own)
IMAGE = os.environ.get("LABYRINTH_IMAGE_ROOT")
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


# a variable a profile file or one of the tunables sets: `@{NAME} = VALUE...`, `@{NAME} += VALUE...`
VARIABLE = re.compile(r"^\s*(@\{\w+\})\s*\+?=\s*(.*)$", re.M)


def profiles(text):
    """The profiles of a profile file as (full name, mode, path): no mode flag is enforce, for a child profile too (the
    parser's MODE_UNSPECIFIED, packed as enforce); the path is that of the program a profile is for, as the file writes it,
    None for a child profile and for one that names no program (another program changes into it by its name)."""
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
                path = next((w for w in [name, *m.group("rest").split()[:1]] if w.startswith(("/", "@{"))), None)
                out.append((full, mode, None if parent else path))
                stack.append(full)
            else:
                stack.append(None)  # a block that is not a profile (a conditional, a rule block)
            stack.extend([None] * (net - 1))
        elif net < 0:
            del stack[net:]
    return out


def modes(text):
    """The profiles of a profile file as (full name, mode)."""
    return [(n, m) for n, m, _ in profiles(text)]


def variables(text):
    """What the variables of a profile file or of one of the tunables stand for: name to values."""
    out = {}
    for name, values in VARIABLE.findall(text):
        out.setdefault(name, []).extend(re.sub(r"\s#.*$", "", values).split())
    return out


def written_out(path, known):
    """A program's path as plain globs: each variable's values and each {a,b} written out."""
    m = re.search(r"@\{\w+\}", path)
    if m:
        if not known.get(m.group()):
            raise AssertionError(f"{path}: nothing says what {m.group()} stands for")
        return [p for v in known[m.group()] for p in written_out(path[:m.start()] + v + path[m.end():], known)]
    m = re.search(r"\{([^{}]*)\}", path)
    if m:
        return [p for v in m.group(1).split(",") for p in written_out(path[:m.start()] + v + path[m.end():], known)]
    return [path]


def programs(folder, name):
    """The paths, as globs, of the programs the profile file NAME in FOLDER (an /etc/apparmor.d) is for."""
    text = (folder / name).read_text(encoding="utf-8", errors="replace")
    known = {}
    for p in sorted((folder / "tunables").rglob("*")):
        if p.is_file():
            for k, v in variables(p.read_text(encoding="utf-8", errors="replace")).items():
                known.setdefault(k, []).extend(v)
    known.update(variables(text))
    return [g for _, _, path in profiles(text) if path for g in written_out(path, known)]


def on_image(root, name):
    """Which programs of the profile file NAME are in an image's ROOT."""
    folder = Path(root) / "etc" / "apparmor.d"
    found = {p for g in programs(folder, name) for p in glob.glob(glob.escape(str(root)) + g, recursive=True)}
    return sorted(p[len(str(root)):] for p in found)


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

    def test_the_paths_of_the_programs_a_file_is_for(self):
        with tempfile.TemporaryDirectory(prefix="labyrinth-apparmor-") as t:
            d = Path(t) / "etc" / "apparmor.d"
            (d / "tunables").mkdir(parents=True)
            (d / "tunables" / "multiarch").write_text("# a comment\n@{multiarch}=*-linux-gnu*\n")
            (d / "hostname").write_text("@{bin}={/usr,}/bin\n@{exec}={hostname,domainname}  # both\n"
                                        "profile hostname @{bin}/@{exec} flags=(complain) {\n  @{bin}/@{exec} mr,\n}\n")
            (d / "samba").write_text("profile one /usr/lib*/samba/{,samba/}one {\n  profile child /usr/bin/child {\n  }\n}\n"
                                     "/usr/lib/@{multiarch}/two {\n}\n")
            (d / "by-name").write_text("profile glycin flags=(attach_disconnected) {\n}\n")
            (d / "odd").write_text("profile odd @{nobody_sets_it}/odd {\n}\n")
            self.assertEqual(programs(d, "hostname"),
                             ["/usr/bin/hostname", "/usr/bin/domainname", "/bin/hostname", "/bin/domainname"])
            self.assertEqual(programs(d, "samba"),
                             ["/usr/lib*/samba/one", "/usr/lib*/samba/samba/one", "/usr/lib/*-linux-gnu*/two"])
            self.assertEqual(programs(d, "by-name"), [])
            with self.assertRaisesRegex(AssertionError, "nothing says what @{nobody_sets_it} stands for"):
                programs(d, "odd")
            # an image as Arch has it: one folder of programs, the others links to it
            (Path(t) / "usr" / "bin").mkdir(parents=True)
            (Path(t) / "bin").symlink_to("usr/bin")
            (Path(t) / "usr" / "lib" / "samba" / "samba").mkdir(parents=True)
            (Path(t) / "usr" / "lib64").symlink_to("lib")
            self.assertEqual((on_image(t, "hostname"), on_image(t, "samba")), ([], []))
            (Path(t) / "usr" / "bin" / "domainname").symlink_to("/nowhere/on/this/computer")
            (Path(t) / "usr" / "lib" / "samba" / "samba" / "one").touch()
            self.assertEqual(on_image(t, "hostname"), ["/bin/domainname", "/usr/bin/domainname"])
            self.assertEqual(on_image(t, "samba"), ["/usr/lib/samba/samba/one", "/usr/lib64/samba/samba/one"])


@unittest.skipUnless(IMAGE, "LABYRINTH_IMAGE_ROOT names no image")
class OnTheImage(unittest.TestCase):
    def test_a_switched_off_profile_s_program_is_not_on_the_image(self):
        d = Path(IMAGE) / "etc" / "apparmor.d"
        off = sorted(p.name for p in (d / "disable").iterdir() if (d / p.name).is_file())
        self.assertTrue(off, f"{d}/disable switches nothing off")
        self.assertEqual({n: found for n in off if (found := on_image(IMAGE, n))}, {},
                         "Labyrinth brings these programs: move their links to profile/airootfs/etc/apparmor.d/force-complain")
        idle = [n for n in sorted(p.name for p in (d / "force-complain").iterdir() if (d / p.name).is_file())
                if programs(d, n) and not on_image(IMAGE, n)]
        if idle:
            print(f"    AppArmor: loaded although the program is not on this image: {' '.join(idle)}")
        print(f"    AppArmor: {len(off)} profiles switched off, none of their programs is on the image")


class ForcedToComplain(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.mkdtemp(prefix="labyrinth-apparmor-")
        pkg = fetch_package(cls.tmp)
        out = Path(cls.tmp) / "pkg"
        out.mkdir()
        subprocess.run(["bsdtar", "-xf", str(pkg), "-C", str(out), "etc/apparmor.d"], check=True)
        cls.folder = d = out / "etc" / "apparmor.d"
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
        cls.off = {p.name: os.readlink(p) for p in OFF.iterdir()} if OFF.is_dir() else {}

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def test_the_package_s_profiles_were_read(self):
        self.assertGreater(len(self.files), 100, "the apparmor package brings about 145 profile files")
        self.assertEqual([n for n, ps in self.files.items() if not ps], [], "a profile file in which no profile was found")
        self.assertTrue(self.enforcing, "4.1.8 has some 65 enforcing files and 5.0.2 some 121 (ping, avahi-daemon, unix-chkpwd, ...)")

    def test_every_enforcing_profile_is_forced_to_complain_switched_off_or_on_labyrinth_s_list(self):
        names = allowed()
        missing = sorted(f for f, ps in self.enforcing.items()
                         if f not in self.links and f not in self.off
                         and not all(on_list(n, names) for n, m in ps if m in ENFORCING))
        self.assertEqual(missing, [], "enforcing profile files with no link in profile/airootfs/etc/apparmor.d: in force-complain "
                                      "when Labyrinth brings the program, in disable when it does not")

    def test_each_switched_off_file_is_the_package_s_names_its_programs_and_has_one_link(self):
        self.assertTrue(self.off, f"{OFF} switches nothing off")
        self.assertEqual({n: t for n, t in self.off.items() if t != f"../{n}"}, {}, "a link points at ../NAME")
        self.assertEqual(sorted(set(self.off) & set(self.links)), [], "a file is switched off or in complain mode, not both")
        known = sorted(n for n in self.off if n in self.files)
        self.assertEqual([] if self.older else sorted(set(self.off) - set(known)), [], "links to profiles the package no longer has")
        # a profile without a path is one that another program changes into: that would fail with it switched off
        nameless = [n for n in known
                    if any(not path and "//" not in name for name, _, path in profiles((self.folder / n).read_text(errors="replace")))]
        self.assertEqual(nameless, [], "a profile that names no program stays loaded")
        self.assertEqual([n for n in known if not programs(self.folder, n)], [], "the programs it is for")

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
        links = {f"/etc/apparmor.d/{d}/{n}" for d, names in (("force-complain", self.links), ("disable", self.off)) for n in names}
        self.assertEqual(sorted(links - packaged), [])


if __name__ == "__main__":
    unittest.main()
