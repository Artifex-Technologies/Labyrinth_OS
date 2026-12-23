#!/usr/bin/env python3
"""One program looks after the network, on the live medium too: NetworkManager (LAB-209). The medium's first start has no machine-id,
so systemd applies its presets, and its own list enables networkd beside NetworkManager: networkd manages nothing there, and
network-online.target came only when its wait had given up, two minutes in. Here: scripts/build.sh's links and the presets, put
together as that start does it (systemctl on a made-up system), leave NetworkManager and its wait alone in charge.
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


if __name__ == "__main__":
    unittest.main()
