"""The login screen's PAM services (LAB-171): greetd runs the greeter account under greetd-greeter, which has no keyring line,
and a person's sign-in under greetd, which unlocks the login keyring with the password. Without greetd-greeter greetd falls
back to greetd's service, and gnome-keyring-daemon then runs as the greeter (home /) and cannot make its folder.
Run: python tests/test_greetd_pam.py"""
import os
import subprocess
import tomllib
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
ETC = os.path.join(ROOT, "profile", "airootfs", "etc")
GREETER = "greetd-greeter"


def rules(name):
    """The PAM file's lines as (type, control, module, args); a bracketed control may hold spaces."""
    out = []
    with open(os.path.join(ETC, "pam.d", name), encoding="utf-8") as f:
        for line in f:
            line = line.split("#", 1)[0].strip()
            if not line:
                continue
            kind, rest = line.split(None, 1)
            if rest.startswith("["):
                control, rest = rest[1:].split("]", 1)
                control = f"[{control}]"
            else:
                control, rest = rest.split(None, 1)
            module, *args = rest.split()
            out.append((kind.lstrip("-"), control, module, args))
    return out


def config(name):
    with open(os.path.join(ETC, "greetd", name), "rb") as f:
        return tomllib.load(f)


class GreeterService(unittest.TestCase):
    def test_both_configs_run_the_greeter_under_its_own_service(self):
        # greetd reads default_session.service (default greetd-greeter) for the greeter, general.service (default greetd)
        # for a sign-in and for the live medium's initial_session
        for name in ("config.toml", "live.toml"):
            c = config(name)
            self.assertEqual(c["default_session"].get("service"), GREETER, name)
            self.assertNotIn("service", c.get("general", {}), f"{name}: a sign-in keeps greetd's own service")
            self.assertNotIn("service", c.get("initial_session", {}), f"{name}: the live user signs in through greetd's")

    def test_the_greeter_starts_no_keyring(self):
        self.assertTrue(os.path.isfile(os.path.join(ETC, "pam.d", GREETER)), "greetd would fall back to greetd's service")
        lines = rules(GREETER)
        self.assertEqual([l for l in lines if "keyring" in l[2]], [])
        # what it includes is pambase's system-login, which has no keyring line; never greetd's own service
        self.assertEqual(sorted({l[2] for l in lines if l[1] in ("include", "substack")}), ["system-login"])
        self.assertFalse(os.path.exists(os.path.join(ETC, "pam.d", "system-login")), "pambase's, not one of ours")

    def test_the_greeter_service_lets_no_password_through_by_itself(self):
        # greetd never authenticates the greeter; were this service asked, the sign-in's own checks answer
        lines = rules(GREETER)
        self.assertEqual([l for l in lines if l[0] == "auth"], [("auth", "include", "system-login", [])])
        self.assertEqual([l for l in lines if l[0] == "account"], [("account", "include", "system-login", [])])
        self.assertEqual([l for l in lines if l[0] == "password"], [("password", "required", "pam_deny.so", [])])

    def test_the_greeter_keeps_its_session(self):
        # system-login's session in its order, without what only a person's sign-in needs (lastlog2, motd, mail,
        # systemd-homed; an include would bring them back). pam_systemd: the greeter's logind session (class greeter) on
        # the seat, which cage needs; pam_limits: every session's limits (limits.d/20-labyrinth-nice.conf); pam_env:
        # /etc/environment for cage. The whole list, so that no line that could refuse the session (and with it the login
        # screen) slips in
        session = [l[1:] for l in rules(GREETER) if l[0] == "session"]
        self.assertEqual(session, [("optional", "pam_loginuid.so", []),
                                   ("optional", "pam_keyinit.so", ["force", "revoke"]),
                                   ("required", "pam_limits.so", []),
                                   ("required", "pam_unix.so", []),
                                   ("optional", "pam_umask.so", []),
                                   ("optional", "pam_systemd.so", []),
                                   ("required", "pam_env.so", [])])

    def test_an_update_brings_it_to_every_install(self):
        # greetd ships no greetd-greeter, so labyrinth-system-files owns it
        listed = subprocess.run([os.path.join(ROOT, "scripts", "system-files.sh")], check=True, capture_output=True,
                                text=True).stdout.split()
        self.assertIn(f"/etc/pam.d/{GREETER}", listed)


class SignInService(unittest.TestCase):
    def test_a_sign_in_still_unlocks_the_login_keyring(self):
        keyring = [l for l in rules("greetd") if l[2] == "pam_gnome_keyring.so"]
        self.assertEqual(keyring, [("auth", "optional", "pam_gnome_keyring.so", []),
                                   ("password", "optional", "pam_gnome_keyring.so", ["use_authtok"]),
                                   ("session", "optional", "pam_gnome_keyring.so", ["auto_start"])])
        for kind in ("auth", "account", "password", "session"):
            self.assertIn((kind, "include", "system-login", []), rules("greetd"), kind)


if __name__ == "__main__":
    unittest.main()
