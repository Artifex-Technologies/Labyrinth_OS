//! labyrinth-first-components in the user's session, as a whole program: stand-ins for the programs it runs are its only PATH.
//! What the service does as root is tested in src/first_components.rs.

mod common;

use common::{exists, read, stub, write, TempDir};
use std::process::Command;

const COMPONENTS: &str = r#"{"components": [
    {"id": "alpha", "name": "Alpha", "description": "a", "packages": ["alpha-pkg"]},
    {"id": "beta", "name": "Beta", "description": "b", "packages": [], "aur": ["beta-aur"]}
], "presets": {}}"#;

struct Session {
    d: TempDir,
}

impl Session {
    /// A session with LIST. The service (`systemctl show`) is what the file `state` says (its ActiveState; the first look at it
    /// active is also its end); pkexec starts it.
    fn new(list: &str) -> Session {
        let d = TempDir::new();
        std::fs::create_dir_all(d.p("bin")).unwrap();
        std::fs::create_dir_all(d.p("run")).unwrap();
        write(&d.p("components.json"), COMPONENTS);
        write(&d.p("list.json"), list);
        write(&d.p("state"), "inactive\n");
        let (root, bin) = (d.p(""), d.p("bin"));
        // "said" is everything the person sees or is asked, in order
        stub(&bin, "notify-send", &format!("shift 4; echo \"SAID $1: $2\" >> {root}said"));
        stub(&bin, "nmcli", "echo full");
        stub(&bin, "pacman", &format!("[ \"$1\" = -Qq ] || exit 0; while read -r l; do echo \"$l\"; done < {root}installed"));
        write(&d.p("installed"), "base\n");
        // at its end it leaves the list as the file `left` says (empty: all is in); with the file `away` there it goes away itself,
        // as when the update replaces it
        let show = format!(
            "read -r s < {root}state; echo \"ActiveState=$s\"\n\
             [ \"$s\" = active ] || exit 0\n[ -e {root}away ] && exec /usr/bin/mv {root}bin/systemctl {root}kept\necho inactive > {root}state\n\
             while read -r l; do echo \"$l\"; done < {root}left > {root}list.json"
        );
        stub(&bin, "systemctl", &show);
        let service = format!("echo \"PASSWORD $*\" >> {root}said; [ -e {root}refused ] && exit 126\necho active > {root}state");
        stub(&bin, "pkexec", &service);
        write(&d.p("left"), "");
        stub(&bin, "labyrinth-apps", &format!("echo \"APPS $*\" >> {root}said; [ ! -e {root}broken ]"));
        Session { d }
    }

    fn run(&self) -> (i32, Vec<String>) {
        let _ = std::fs::remove_file(self.d.p("said"));
        let out = Command::new(env!("CARGO_BIN_EXE_labyrinth-first-components"))
            .env_clear()
            .env("PATH", self.d.p("bin"))
            .env("HOME", self.d.p("home"))
            .env("USER", "ada")
            .env("XDG_RUNTIME_DIR", self.d.p("run"))
            .env("LABYRINTH_FIRST_COMPONENTS", self.d.p("list.json"))
            .env("LABYRINTH_FIRST_COMPONENTS_SETTLE", "0")
            .env("LABYRINTH_COMPONENTS", self.d.p("components.json"))
            .env("AGORA_SUDO", self.d.p("no-password-box"))
            .output()
            .unwrap();
        assert!(out.stderr.is_empty(), "{}", String::from_utf8_lossy(&out.stderr));
        (out.status.code().unwrap(), read(&self.d.p("said")).lines().map(String::from).collect())
    }

    fn list(&self) -> String {
        read(&self.d.p("list.json"))
    }
}

const ALPHA: &str = r#"{"user": "ada", "components": ["alpha"]}"#;
const BOTH: &str = r#"{"user": "ada", "components": ["alpha", "beta"]}"#;
const BETA: &str = r#"{"user": "ada", "components": ["beta"]}"#;
/// What the service leaves when it has done its part of `BOTH`.
const LEFT: &str = "{\"user\": \"ada\", \"components\": [\"beta\"], \"begun\": true, \"builds\": true}\n";
const ASK: &str = "PASSWORD /usr/bin/labyrinth-first-components start";

#[test]
fn it_says_what_is_coming_asks_once_and_says_when_it_is_done() {
    let s = Session::new(ALPHA);
    let (rc, said) = s.run();
    assert_eq!((rc, said.len()), (0, 3), "{said:?}");
    assert!(said[0].starts_with("SAID Installing what you chose: Getting the system's updates and Alpha."), "{said:?}");
    assert_eq!(said[1], ASK);
    assert!(said[2].starts_with("SAID Installed: Alpha is ready."), "{said:?}");
    // the next sign-in: nothing
    write(&s.d.p("state"), "inactive\n");
    assert_eq!(s.run(), (0, vec![]));
}

#[test]
fn it_waits_on_while_the_update_replaces_systemctl() {
    let s = Session::new(ALPHA);
    write(&s.d.p("away"), "");
    let (kept, away, there) = (s.d.p("kept"), s.d.p("away"), s.d.p("bin/systemctl"));
    let back = std::thread::spawn(move || {
        while !exists(&kept) {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        // one look or two find none
        std::thread::sleep(std::time::Duration::from_secs(3));
        std::fs::remove_file(away).unwrap();
        std::fs::rename(kept, there).unwrap();
    });
    let (rc, said) = s.run();
    back.join().unwrap();
    assert_eq!((rc, said.len()), (0, 3), "{said:?}");
    assert!(said[2].starts_with("SAID Installed: Alpha is ready."), "{said:?}");
}

#[test]
fn a_new_sign_in_takes_up_the_wait_without_asking() {
    let s = Session::new(ALPHA);
    write(&s.d.p("state"), "active\n");
    let (rc, said) = s.run();
    assert_eq!((rc, said.len()), (0, 1), "{said:?}");
    assert!(said[0].starts_with("SAID Installed: Alpha is ready."), "{said:?}");
}

#[test]
fn a_failed_service_is_said_and_waits_for_the_next_sign_in() {
    let s = Session::new(ALPHA);
    write(&s.d.p("left"), &format!("{ALPHA}\n"));
    let (rc, said) = s.run();
    assert_eq!((rc, said.len()), (0, 3), "{said:?}");
    let failed = "SAID Could not install Alpha: Details: journalctl -u labyrinth-first-install.service. It will be tried again";
    assert!(said[2].starts_with(failed), "{said:?}");
    // a reconnect in the same session
    assert_eq!(s.run(), (0, vec![]));
    // the next sign-in
    std::fs::remove_file(s.d.p("run/labyrinth-first-components.failed")).unwrap();
    assert_eq!(s.run().1[1], ASK);
}

#[test]
fn a_refused_password_installs_nothing() {
    let s = Session::new(BOTH);
    write(&s.d.p("refused"), "");
    let (rc, said) = s.run();
    assert_eq!((rc, said.len()), (0, 3), "{said:?}");
    assert!(said[2].starts_with("SAID Could not install Alpha, Beta: No password was given. It will be tried again"), "{said:?}");
    assert_eq!(s.list(), BOTH);
}

#[test]
fn what_is_built_comes_after_the_service() {
    let s = Session::new(BOTH);
    write(&s.d.p("left"), LEFT);
    write(&s.d.p("broken"), "");
    let (rc, said) = s.run();
    assert_eq!(rc, 0);
    let first: Vec<&str> = said.iter().map(|l| l.split(". ").next().unwrap()).collect();
    assert_eq!(
        first,
        [
            "SAID Installing what you chose: Getting the system's updates and Alpha, Beta",
            ASK,
            "SAID One more step: Beta is built on this computer",
            "APPS install beta",
            "SAID Could not install Beta: Details: ~/.local/state/labyrinth/first-components.log",
        ]
    );
    // the next sign-in: only what is left, on a system brought up to date again
    std::fs::remove_file(s.d.p("run/labyrinth-first-components.failed")).unwrap();
    std::fs::remove_file(s.d.p("broken")).unwrap();
    let (rc, said) = s.run();
    assert_eq!((rc, said.len()), (0, 5), "{said:?}");
    assert!(said[0].starts_with("SAID Installing what you chose: Getting the system's updates and Beta. "), "{said:?}");
    assert_eq!((said[1].as_str(), said[3].as_str()), (ASK, "APPS install beta"));
    assert!(said[4].starts_with("SAID Installed: Beta is ready."), "{said:?}");
    assert!(!exists(&s.d.p("list.json")));
}

#[test]
fn a_list_whose_parts_are_all_there_goes_without_a_question() {
    let s = Session::new(r#"{"user": "ada", "components": ["alpha", "renamed-since"]}"#);
    write(&s.d.p("installed"), "alpha-pkg\nbase\n");
    assert_eq!(s.run(), (0, vec![]));
    assert!(!exists(&s.d.p("list.json")));
    // nothing on it is a component any more
    let s = Session::new(r#"{"user": "ada", "components": ["renamed-since"], "begun": true}"#);
    assert_eq!(s.run(), (0, vec![]));
    assert!(!exists(&s.d.p("list.json")));
}

#[test]
fn a_part_that_is_there_without_its_setup_is_asked_for_once() {
    // the service had begun and did not finish; the part came from Agora since, or its packages were in before its setup
    let s = Session::new(r#"{"user": "ada", "components": ["alpha"], "begun": true}"#);
    write(&s.d.p("installed"), "alpha-pkg\nbase\n");
    write(&s.d.p("refused"), "");
    let (rc, said) = s.run();
    assert_eq!((rc, said.len()), (0, 2), "{said:?}");
    assert!(said[0].contains("Getting the system's updates and finishing the set-up of Alpha."), "{said:?}");
    assert_eq!(said[1], ASK);
    assert!(!exists(&s.d.p("list.json")), "a closed box is an answer");
}

#[test]
fn a_service_that_was_stopped_is_no_success() {
    // systemd calls it one; the list knows better, with only builds on it too
    for left in [ALPHA, BETA, r#"{"user": "ada", "components": ["beta"], "begun": true, "builds": false}"#] {
        let s = Session::new(BOTH);
        write(&s.d.p("left"), &format!("{left}\n"));
        let (_, said) = s.run();
        assert_eq!(said.len(), 3, "{said:?}");
        assert!(said[2].starts_with("SAID Could not install Alpha, Beta: Details: journalctl"), "{said:?}");
    }
}

#[test]
fn roots_two_parts_are_only_for_root() {
    if unsafe { libc::geteuid() } == 0 {
        return; // CI's container: they would run
    }
    for part in ["start", "install"] {
        let out = Command::new(env!("CARGO_BIN_EXE_labyrinth-first-components")).arg(part).env_clear().output().unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&out.stderr).contains("needs root"));
    }
    let out = Command::new(env!("CARGO_BIN_EXE_labyrinth-first-components")).arg("now").env_clear().output().unwrap();
    assert_eq!(out.status.code(), Some(2));
}
