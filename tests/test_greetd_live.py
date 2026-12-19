"""greetd's configs: the live medium's is the installed one plus the live user's autologin, and both start the login screen
through Yggdrasil's greeter-cage, which gives cage the system's keyboard layout (YGG-493). The recipe that installs it is
Yggdrasil's (YGGDRASIL_DIR, else ../Yggdrasil; that test is left out when it is not there).
python tests/test_greetd_live.py"""
import os
import tomllib
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
ETC = os.path.join(ROOT, "profile", "airootfs", "etc")
YGG = os.environ.get("YGGDRASIL_DIR") or os.path.join(os.path.dirname(ROOT), "Yggdrasil")
LOCK_RECIPE = os.path.join(YGG, "packages", "pkgbuilds", "yggdrasil-lock", "PKGBUILD")
GREETER_CAGE = "/usr/lib/yggdrasil/greeter-cage"


def load(name):
    with open(os.path.join(ETC, "greetd", name), "rb") as f:
        return tomllib.load(f)


class GreetdLive(unittest.TestCase):
    def test_the_login_screen_is_the_same(self):
        live, installed = load("live.toml"), load("config.toml")
        self.assertEqual(live["terminal"], installed["terminal"])
        self.assertEqual(live["default_session"], installed["default_session"])

    def test_only_the_live_config_signs_in_by_itself(self):
        self.assertNotIn("initial_session", load("config.toml"))
        s = load("live.toml")["initial_session"]
        self.assertEqual(s["user"], "live")
        self.assertIn("/usr/bin/yggdrasil-compositor-session", s["command"])

    def test_greetd_reads_the_live_config_and_the_installer_removes_it(self):
        dropin = open(os.path.join(ETC, "systemd", "system", "greetd.service.d", "live.conf")).read()
        self.assertIn("--config /etc/greetd/live.toml", dropin)
        # the clean-up is labyrinth-tools' labyrinth-install-cleanup (Rust)
        cleanup = open(os.path.join(ROOT, "packages", "tools", "src", "install_cleanup.rs")).read()
        self.assertIn("/etc/greetd/live.toml", cleanup)
        self.assertIn("/etc/systemd/system/greetd.service.d/live.conf", cleanup)


class GreeterStart(unittest.TestCase):
    def test_the_login_screen_starts_through_greeter_cage(self):
        # cage started from here directly would build xkb's default keymap (US), whatever layout the install was set up with
        for name in ("config.toml", "live.toml"):
            command = load(name)["default_session"]["command"]
            self.assertIn(f"; {GREETER_CAGE} >/dev/null 2>&1; s=$?;", command, name)
            self.assertNotIn("cage -s", command, f"{name}: cage only through greeter-cage")

    @unittest.skipUnless(os.path.isfile(LOCK_RECIPE), "no Yggdrasil checkout")
    def test_yggdrasil_lock_installs_it(self):
        # a config naming a program its system lacks leaves no login screen
        with open(LOCK_RECIPE, encoding="utf-8") as f:
            self.assertIn(f'"$pkgdir{GREETER_CAGE}"', f.read())


if __name__ == "__main__":
    unittest.main()
