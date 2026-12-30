#!/usr/bin/env python3
"""One program looks after the network, on the live medium too: NetworkManager (LAB-209). The medium's first start has no machine-id,
so systemd applies its presets, and its own list enables networkd beside NetworkManager: networkd manages nothing there, and
network-online.target came only when its wait had given up, two minutes in. Here: scripts/build.sh's links and the presets, put
together as that start does it (systemctl on a made-up system), leave NetworkManager and its wait alone in charge.
And on an installed system the clock is set over the network, and a crash's records leave the firmware's memory.
Run: python tests/test_network_services.py"""

import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PRESET = ROOT / "profile" / "airootfs" / "usr" / "lib" / "systemd" / "system-preset" / "50-labyrinth.preset"
# what systemd 262 ships of its own list (90-systemd.preset) and at its end (99-default.preset)
SYSTEMDS = "enable getty@.service\nenable systemd-networkd.service\nenable systemd-networkd-wait-online.service\nenable reboot.target\n"
UNITS = {
    "NetworkManager.service": "WantedBy=multi-user.target\nAlso=NetworkManager-wait-online.service\n",
    "NetworkManager-wait-online.service": "WantedBy=network-online.target\n",
    "systemd-networkd.service": "WantedBy=multi-user.target\nAlso=systemd-networkd.socket\n",
    "systemd-networkd.socket": "WantedBy=sockets.target\n",
    "systemd-networkd-wait-online.service": "WantedBy=network-online.target\n",
}


def wiring():
    """build.sh's own lines that make the image's links: from `sysd=` to the first other command after NetworkManager's."""
    lines = (ROOT / "scripts" / "build.sh").read_text(encoding="utf-8").splitlines()
    first = next(i for i, l in enumerate(lines) if l.startswith('sysd="$profile_build_dir/'))
    out = []
    for line in lines[first:]:
        if line.startswith("userd="):
            break
        if line and not line.startswith("#"):
            out.append(line)
    assert all(re.match(r"(sysd=|mkdir -p |ln -sf )", l) for l in out), out
    return "\n".join(["set -eu", *out])


@unittest.skipUnless(shutil.which("systemctl"), "no systemctl here")
class TheMediumsFirstStart(unittest.TestCase):
    def first_start(self, ours):
        """{target: [what it pulls in]} of the network's units, after the links and the presets of a first start."""
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp) / "airootfs"
            units, presets = root / "usr/lib/systemd/system", root / "usr/lib/systemd/system-preset"
            units.mkdir(parents=True)
            presets.mkdir()
            for name, install in UNITS.items():
                kind = "[Socket]\nListenStream=/run/made-up\n" if name.endswith(".socket") else "[Service]\nExecStart=/usr/bin/true\n"
                (units / name).write_text(f"[Unit]\nDescription=made up\n{kind}[Install]\n{install}", encoding="utf-8")
            (presets / "90-systemd.preset").write_text(SYSTEMDS, encoding="utf-8")
            (presets / "99-default.preset").write_text("disable *\n", encoding="utf-8")
            if ours:
                shutil.copy(PRESET, presets)
            subprocess.run(["bash", "-c", wiring()], check=True, env={"PATH": "/usr/bin", "profile_build_dir": tmp})
            # what systemd does itself at a first start: it only ever enables then
            subprocess.run(["systemctl", f"--root={root}", "preset-all", "--preset-mode=enable-only"], check=True, capture_output=True)
            wants = {}
            for link in sorted((root / "etc/systemd/system").glob("*.wants/*")):
                if "etwork" in link.name:
                    wants.setdefault(link.parent.name.removesuffix(".wants"), []).append(link.name)
            return wants

    def test_networkmanager_alone_and_its_wait(self):
        self.assertEqual(
            self.first_start(ours=True),
            {"multi-user.target": ["NetworkManager.service"], "network-online.target": ["NetworkManager-wait-online.service"]},
        )

    def test_systemds_own_list_would_add_networkd(self):
        # so that the test above cannot pass for another reason
        self.assertEqual(
            self.first_start(ours=False),
            {
                "multi-user.target": ["NetworkManager.service", "systemd-networkd.service"],
                "network-online.target": ["NetworkManager-wait-online.service", "systemd-networkd-wait-online.service"],
                "sockets.target": ["systemd-networkd.socket"],
            },
        )


@unittest.skipUnless(shutil.which("systemctl"), "no systemctl here")
class AnInstalledSystem(unittest.TestCase):
    def test_the_install_switches_on_the_clock_over_the_network(self):
        """An install is a copy of the image with an empty /etc/machine-id, which systemd does not take for a first start: no start of
        it ever applies systemd's presets, so what labyrinth-install-bootfinish enables is all there is (LAB-258: the clock was off on
        every new system)."""
        finish = (ROOT / "packages" / "tools" / "src" / "bootfinish.rs").read_text(encoding="utf-8")
        services = re.findall(r'^    "([^"]+)",$', re.search(r"pub const SERVICES: \[&str; \d+\] = \[(.*?)\];", finish, re.S).group(1), re.M)
        with tempfile.TemporaryDirectory() as root:
            units = Path(root) / "usr/lib/systemd/system"
            units.mkdir(parents=True)
            # as systemd ships it
            (units / "systemd-timesyncd.service").write_text(
                "[Service]\nExecStart=/usr/bin/true\n[Install]\nWantedBy=sysinit.target\nAlias=dbus-org.freedesktop.timesync1.service\n",
                encoding="utf-8")
            for unit in services:
                if (units / unit).exists():
                    subprocess.run(["systemctl", f"--root={root}", "enable", unit], check=True, capture_output=True)
            etc = Path(root) / "etc/systemd/system"
            self.assertTrue((etc / "sysinit.target.wants/systemd-timesyncd.service").is_symlink(), services)
            self.assertTrue((etc / "dbus-org.freedesktop.timesync1.service").is_symlink(), "timedated finds it by this name")

    def test_a_crash_s_records_are_taken_out_of_the_firmware(self):
        """systemd-pstore saves and deletes what a kernel wrote into the firmware as it crashed. The link that starts it is a file of
        labyrinth-system-files, not one in /etc: new installs have it from the image, older ones from an update (LAB-259)."""
        link = "/usr/lib/systemd/system/sysinit.target.wants/systemd-pstore.service"
        files = subprocess.run([str(ROOT / "scripts" / "system-files.sh")], check=True, capture_output=True, encoding="utf-8").stdout
        self.assertIn(link, files.split())
        with tempfile.TemporaryDirectory() as root:
            units = Path(root) / "usr/lib/systemd/system"
            (units / "sysinit.target.wants").mkdir(parents=True)
            (units / "systemd-pstore.service").write_text(
                "[Service]\nExecStart=/usr/bin/true\n[Install]\nWantedBy=sysinit.target\n", encoding="utf-8")
            shutil.copy(ROOT / "profile" / "airootfs" / link[1:], Path(root) / link[1:], follow_symlinks=False)
            self.assertTrue((Path(root) / link[1:]).samefile(units / "systemd-pstore.service"))


if __name__ == "__main__":
    unittest.main()
