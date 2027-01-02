//! labyrinth-stable-driver in the user's session, as a whole program: stand-ins for the programs it runs are its only PATH. What its
//! service runs as root is tested in src/stable_driver.rs, which drivers a computer needs in src/gpu.rs.

mod common;

use common::{exists, stub, write, TempDir};
use std::process::Command;

struct Session {
    d: TempDir,
}

impl Session {
    /// An AMD computer with Steam and the development version of the 32-bit driver, which came because Steam needed one. The person
    /// answers ANSWER to the question. The service brings the stable driver, or not when there is a file `fails`.
    fn new(answer: &str) -> Session {
        let d = TempDir::new();
        let bin = d.p("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let card = d.p("sys/bus/pci/devices/0000:03:00.0");
        for (file, text) in [("class", "0x030000\n"), ("vendor", "0x1002\n"), ("device", "0x744c\n")] {
            write(&format!("{card}/{file}"), text);
        }
        let root = d.p("");
        // every query as pacman answers it: a name also by what provides it, `-d` only for what came by itself
        let pacman = format!(
            "case \"$*\" in\n\
             '-Qqd lib32-mesa-git') [ -e {root}changed ] && exit 1; [ -e {root}by-name ] && exit 1; echo lib32-mesa-git;;\n\
             '-Q mesa') if [ -e {root}mesa-git ]; then echo 'mesa-git 27-1'; else echo 'mesa 26-1'; fi;;\n\
             '-Q nvidia-utils') [ ! -e {root}old-series ] && exit 1; echo 'nvidia-580xx-utils 580-1';;\n-Q*) echo \"$2 1-1\";;\n\
             -Si*) [ ! -e {root}no-lists ];;\n*) echo \"PACMAN $*\" >> {root}said; exit 1;;\nesac"
        );
        stub(&bin, "pacman", &pacman);
        let said = format!(
            "for w in \"$@\"; do [ \"$b\" = 1 ] && t=$w && b=2; [ \"$w\" = -- ] && b=1; l=$w; done\n\
             if [ -n \"$t\" ]; then echo \"ASKED $t\" >> {root}said; [ -e {root}no-desktop ] && exit 1; [ -e {root}later ] && : > {root}offline; echo '{answer}'; exit 0; fi\n\
             shift 4; echo \"SAID $1: $2\" >> {root}said"
        );
        stub(&bin, "notify-send", &said);
        stub(&bin, "nmcli", &format!("if [ -e {root}offline ]; then echo none; else echo full; fi"));
        let show = format!("read -r s < {root}state; echo \"ActiveState=$s\"; echo inactive > {root}state");
        stub(
            &bin,
            "systemctl",
            &format!("[ \"$1\" = is-system-running ] && {{ [ -e {root}down ] && echo stopping || echo running; exit; }}\n{show}"),
        );
        stub(&bin, "timeout", "shift; exec \"$@\"");
        stub(&bin, "busctl", "exit 1");
        let service = format!("[ -e {root}fails ] || : > {root}changed; echo active > {root}state");
        stub(&bin, "pkexec", &format!("echo \"PASSWORD $*\" >> {root}said; [ -e {root}refused ] && exit 126\n{service}"));
        write(&d.p("state"), "inactive\n");
        Session { d }
    }

    fn with(self, file: &str) -> Session {
        write(&self.d.p(file), "x");
        self
    }

    /// One sign-in: everything the person saw or was asked, in order.
    fn start(&self) -> Vec<String> {
        let _ = std::fs::remove_file(self.d.p("said"));
        let o = Command::new(env!("CARGO_BIN_EXE_labyrinth-stable-driver"))
            .env_clear()
            .env("PATH", self.d.p("bin"))
            .env("HOME", self.d.p("home"))
            .env("LABYRINTH_FIRST_COMPONENTS", self.d.p("list.json"))
            .env("LABYRINTH_FIRST_COMPONENTS_SETTLE", "0")
            .env("LABYRINTH_FIRST_COMPONENTS_REPLACED", self.d.p("replaced"))
            .env("LABYRINTH_HW_SYS", self.d.p("sys"))
            .env("LABYRINTH_HW_LOCK", self.d.p("db.lck"))
            .output()
            .unwrap();
        assert!(!String::from_utf8_lossy(&o.stderr).contains("panicked"), "{}", String::from_utf8_lossy(&o.stderr));
        common::read(&self.d.p("said")).lines().map(String::from).collect()
    }

    fn told(&self) -> bool {
        exists(&self.d.p("home/.local/state/labyrinth/stable-driver-told"))
    }
}

const ASKED: &str = "ASKED Use the stable graphics driver for games?";
const PASSWORD: &str = "PASSWORD --disable-internal-agent /usr/bin/labyrinth-stable-driver start";
const BY_HAND: &str = "Run this in a terminal: run0 pacman -Syu --asdeps lib32-mesa lib32-vulkan-radeon";

#[test]
fn a_yes_has_the_password_asked_and_the_driver_changed() {
    let s = Session::new("stable");
    let said = s.start();
    assert_eq!(said[..2], [ASKED, PASSWORD], "{said:?}");
    assert!(said[2].starts_with("SAID Changing the graphics driver: "), "{said:?}");
    assert!(said[3].starts_with("SAID The stable graphics driver is installed: "), "{said:?}");
    assert_eq!(said.len(), 4, "{said:?}");
    assert!(s.start().is_empty(), "nothing is left to change");
}

#[test]
fn any_answer_is_the_last_word() {
    for answer in ["keep", ""] {
        let s = Session::new(answer);
        assert_eq!(s.start(), [ASKED], "{answer:?}");
        assert!(s.told() && s.start().is_empty(), "{answer:?}: asked once");
    }
}

#[test]
fn a_change_that_did_not_come_about_names_the_command() {
    for (file, why) in [("refused", "No password was entered."), ("fails", "Details: journalctl -u labyrinth-stable-driver.")] {
        let s = Session::new("stable").with(file);
        let said = s.start();
        assert_eq!(said.last().unwrap(), &format!("SAID Couldn't change the graphics driver: {why} {BY_HAND}"), "{said:?}");
        assert!(s.start().is_empty(), "{file}: asked once");
    }
}

#[test]
fn whoever_chose_the_development_version_is_left_alone() {
    // mesa-git in the place of the 64-bit driver, and the 32-bit part installed by its name
    for file in ["mesa-git", "by-name"] {
        let s = Session::new("stable").with(file);
        assert!(s.start().is_empty() && !s.told(), "{file}");
    }
}

/// NVIDIA's series for older cards stands in for nvidia-utils: naming that would have pacman take the series away.
#[test]
fn another_series_of_nvidias_driver_is_not_named_by_what_it_stands_for() {
    let s = Session::new("stable").with("old-series").with("refused");
    write(&s.d.p("sys/bus/pci/devices/0000:03:00.0/vendor"), "0x10de\n");
    let said = s.start();
    assert!(said.last().unwrap().ends_with(" run0 pacman -Syu --asdeps lib32-mesa lib32-nvidia-580xx-utils"), "{said:?}");
}

/// Nothing is asked that could not be done now, and it is asked later.
#[test]
fn a_time_that_does_not_suit_is_not_the_one_time() {
    for file in ["offline", "db.lck", "list.json", "no-lists", "no-desktop"] {
        let s = Session::new("keep").with(file);
        let said = s.start();
        assert_eq!(said.is_empty(), file != "no-desktop", "{file}: {said:?}");
        assert!(!s.told(), "{file}");
        std::fs::remove_file(s.d.p(file)).unwrap();
        assert_eq!(s.start(), [ASKED], "{file}");
    }
}

/// A restart ends pacman during the download, with nothing changed, or the password box: the yes still stands.
#[test]
fn a_yes_that_a_restart_cuts_off_is_not_the_one_time() {
    for with in ["fails", "refused"] {
        let s = Session::new("stable").with(with).with("down");
        let said = s.start();
        assert_eq!(said[..2], [ASKED, PASSWORD], "{said:?}");
        assert!(!said.iter().any(|l| l.contains("Couldn't change") || l.contains("hasn't been changed")) && !s.told(), "{with}: {said:?}");
        for file in ["down", with] {
            std::fs::remove_file(s.d.p(file)).unwrap();
        }
        write(&s.d.p("state"), "inactive\n");
        assert!(s.start().last().unwrap().starts_with("SAID The stable graphics driver is installed: "), "{with}");
    }
}

#[test]
fn a_yes_at_a_bad_moment_costs_no_password_and_is_asked_for_again() {
    let s = Session::new("stable").with("later");
    let why = "SAID The graphics driver hasn't been changed yet: There's no internet connection. You'll be asked again later.";
    assert_eq!(s.start(), [ASKED, why]);
    assert!(!s.told());
}

/// Else it would come again at every sign-in.
#[test]
fn nothing_is_asked_where_the_answer_cannot_be_kept() {
    let s = Session::new("stable").with("home/.local/state");
    assert!(s.start().is_empty());
}

/// The units start nothing where the package is not, and the box that asks for the password knows this program.
#[test]
fn the_units_and_the_policy_name_what_the_program_does() {
    let read = |p: &str| std::fs::read_to_string(format!("{}/{p}", env!("CARGO_MANIFEST_DIR"))).unwrap();
    let (user, system) = (read("units/user/labyrinth-stable-driver.service"), read("units/system/labyrinth-stable-driver.service"));
    for unit in [&user, &system] {
        assert!(unit.lines().any(|l| l == "ConditionPathExistsGlob=/var/lib/pacman/local/lib32-mesa-git-*"), "{unit}");
    }
    assert!(user.lines().any(|l| l == "ConditionPathExists=!%S/labyrinth/stable-driver-told"));
    // an older version from the boot menu keeps nothing, and /home is the real one there
    assert!(user.lines().any(|l| l == "ConditionKernelCommandLine=!systemd.volatile=overlay"));
    let after = system.lines().find_map(|l| l.strip_prefix("After=")).unwrap();
    assert!(after.split(' ').any(|u| u == "labyrinth-update-look.service"), "{after}");
    assert!(system.lines().any(|l| l == "ExecStart=/usr/bin/labyrinth-stable-driver swap"));
    let policy = read("polkit/org.labyrinth.stable-driver.policy");
    assert!(policy.contains(">/usr/bin/labyrinth-stable-driver</annotate>") && policy.contains("<allow_active>auth_admin</allow_active>"));
}
