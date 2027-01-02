//! labyrinth-first-components in the user's session, as a whole program: stand-ins for the programs it runs are its only PATH.
//! What the service does as root is tested in src/first_components.rs.

mod common;

use common::{exists, read, stub, write, TempDir};
use std::process::{Command, Output, Stdio};

const COMPONENTS: &str = r#"{"components": [
    {"id": "alpha", "name": "Alpha", "description": "a", "packages": ["alpha-pkg"]},
    {"id": "beta", "name": "Beta", "description": "b", "packages": [], "aur": ["beta-aur"]},
    {"id": "steam", "name": "Steam and Proton", "description": "s", "packages": ["steam"], "notes": "Start Steam once.",
     "after_install": [["labyrinth-hardware-setup"]]},
    {"id": "razer", "name": "Razer", "description": "r", "packages": ["openrazer"], "notes": "Log out and in once.",
     "add_groups": ["openrazer"], "enable_system": ["input-remapper.service"]}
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
        // at its end it leaves the list as the file `left` says (empty: all is in, and the list is removed); with the file `away` there it goes away itself,
        // as when the update replaces it
        let show = format!(
            "read -r s < {root}state; echo \"ActiveState=$s\"\n\
             [ \"$s\" = active ] || exit 0\n[ -e {root}away ] && exec /usr/bin/mv {root}bin/systemctl {root}kept\necho inactive > {root}state\n\
             if [ -s {root}left ]; then while read -r l; do echo \"$l\"; done < {root}left > {root}list.json; else /usr/bin/rm -f {root}list.json; fi"
        );
        let runs = format!("[ \"$1\" != is-system-running ] || {{ [ -e {root}down ] && echo stopping || echo running; exit; }}");
        stub(&bin, "systemctl", &format!("{runs}\n{show}"));
        stub(&bin, "timeout", "shift; exec \"$@\"");
        stub(&bin, "busctl", "exit 1");
        let service = format!("echo \"PASSWORD $*\" >> {root}said; [ -e {root}refused ] && exit 126\necho active > {root}state");
        stub(&bin, "pkexec", &service);
        write(&d.p("left"), "");
        stub(&bin, "labyrinth-apps", &format!("echo \"APPS $*\" >> {root}said; [ ! -e {root}broken ]"));
        Session { d }
    }

    fn command(&self) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_labyrinth-first-components"));
        c.env_clear()
            .env("PATH", self.d.p("bin"))
            .env("HOME", self.d.p("home"))
            .env("USER", "ada")
            .env("XDG_RUNTIME_DIR", self.d.p("run"))
            .env("LABYRINTH_FIRST_COMPONENTS", self.d.p("list.json"))
            .env("LABYRINTH_FIRST_COMPONENTS_SETTLE", "0")
            .env("LABYRINTH_FIRST_COMPONENTS_REPLACED", self.d.p("replaced"))
            .env("LABYRINTH_COMPONENTS", self.d.p("components.json"))
            .env("AGORA_SUDO", self.d.p("no-password-box"));
        c
    }

    fn start(&self) -> Output {
        self.command().output().unwrap()
    }

    fn run(&self) -> (i32, Vec<String>) {
        let _ = std::fs::remove_file(self.d.p("said"));
        let out = self.start();
        assert!(out.stderr.is_empty(), "{}", String::from_utf8_lossy(&out.stderr));
        (out.status.code().unwrap(), read(&self.d.p("said")).lines().map(String::from).collect())
    }

    /// The next sign-in: how the last one ended is forgotten with the session.
    fn sign_in(&self) -> Vec<String> {
        let _ = std::fs::remove_file(self.d.p("run/labyrinth-first-components.failed"));
        write(&self.d.p("state"), "inactive\n");
        let (rc, said) = self.run();
        assert_eq!(rc, 0);
        said
    }

    /// What the program of before LAB-197 logged: labyrinth-apps' output, one run after the other.
    fn old_log(&self, text: &str) {
        std::fs::create_dir_all(self.d.p("home/.local/state/labyrinth")).unwrap();
        write(&self.d.p("home/.local/state/labyrinth/first-components.log"), text);
    }

    fn list(&self) -> String {
        read(&self.d.p("list.json"))
    }
}

const ALPHA: &str = r#"{"user": "ada", "components": ["alpha"]}"#;
const BOTH: &str = r#"{"user": "ada", "components": ["alpha", "beta"]}"#;
/// What the service leaves when it has done its part of `BOTH`.
const LEFT: &str = "{\"user\": \"ada\", \"components\": [\"beta\"], \"begun\": true, \"builds\": [\"beta\"]}\n";
const STEAM: &str = r#"{"user": "ada", "components": ["steam"]}"#;
/// 1.1.0's program installing Steam, as far as the set-up.
const STEAM_LOG: &str = "==> install 6 package(s) with pacman\n    /usr/lib/agora/sudo pacman -S --needed --noconfirm steam\n\
    ==> set up Steam and Proton as administrator: labyrinth-hardware-setup\n    /usr/lib/agora/sudo /usr/bin/labyrinth-apps setup steam\n\
    ==> set up Steam and Proton: labyrinth-hardware-setup\n    labyrinth-hardware-setup\n==> NVIDIA graphics found: keeping its driver\n";
const STEAM_OPEN: &str = "SAID Couldn't finish setting up Steam and Proton: Run this in a terminal: run0 labyrinth-apps setup steam (this \
                          won't be tried again when you sign in)";
const ASK: &str = "PASSWORD --disable-internal-agent /usr/bin/labyrinth-first-components start";

#[test]
fn it_says_what_is_coming_asks_once_and_says_when_it_is_done() {
    let s = Session::new(ALPHA);
    let (rc, said) = s.run();
    assert_eq!((rc, said.len()), (0, 3), "{said:?}");
    assert!(said[0].contains(" Installing updates and Alpha. "), "{said:?}");
    assert_eq!(said[1], ASK);
    assert!(said[2].starts_with("SAID Installed: Alpha is ready."), "{said:?}");
    // the next sign-in: nothing
    write(&s.d.p("state"), "inactive\n");
    assert_eq!(s.run(), (0, vec![]));
}

#[test]
fn a_restart_is_asked_for_when_the_update_replaced_the_running_kernel() {
    let s = Session::new(ALPHA);
    write(&s.d.p("replaced"), "7.0.0-1-made-up\n");
    let (rc, said) = s.run();
    assert_eq!((rc, said.len()), (0, 4), "{said:?}");
    assert!(said[2].starts_with("SAID Installed: Alpha is ready."), "{said:?}");
    assert_eq!(said[3], "SAID Restart your computer when it suits you: The update installed a new kernel.");
}

/// An update left something unfinished: the next one would not repair that, and its snapshot would be one of the damaged system.
#[test]
fn nothing_is_installed_while_an_update_is_unfinished() {
    let s = Session::new(ALPHA);
    let mut c = Command::new("/usr/bin/bwrap");
    c.args(["--dev-bind", "/", "/", "--tmpfs", "/run", "--ro-bind", &s.d.p("note"), "/run/labyrinth-update-problem.json"]);
    let plain = s.command();
    c.env_clear().envs(plain.get_envs().filter_map(|(k, v)| Some((k, v?))));
    if !Command::new("/usr/bin/bwrap").args(["--dev-bind", "/", "/", "/usr/bin/true"]).output().is_ok_and(|o| o.status.success()) {
        eprintln!("skipped: bubblewrap couldn't make a sandbox here");
        return;
    }
    c.arg(plain.get_program());
    let mut run = |note: &str| {
        write(&s.d.p("note"), note);
        let _ = std::fs::remove_file(s.d.p("said"));
        let out = c.output().unwrap();
        assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
        read(&s.d.p("said"))
    };
    let said = run(r#"{"title": "Your computer might not start again", "text": "It is not finished.", "command": "run0 this repair"}"#);
    assert_eq!(said, "SAID Your computer might not start again: It is not finished. Run this in a terminal: run0 this repair\n");
    assert_eq!(s.list(), ALPHA);
    // a note about something spare holds nothing back
    let spare = r#"{"title": "Some startup files aren't finished", "text": "Spare.", "command": "c", "may_restart": true}"#;
    let said = run(spare);
    assert!(said.contains(ASK) && said.contains("SAID Installed: Alpha is ready."), "{said}");
    assert!(!s.list().contains("alpha"), "{}", s.list());
    // the service's own update is cut short: what is left to build waits for the repair too, and that is no failed try
    write(&s.d.p("list.json"), BOTH);
    write(&s.d.p("left"), LEFT);
    let cut = format!("echo active > {0}state; echo '{1}' > {0}note", s.d.p(""), spare.replace("true", "false").replace('\'', "'\\''"));
    stub(&s.d.p("bin"), "pkexec", &cut);
    let said = run(spare);
    assert!(!said.contains("APPS") && !said.contains("One more step"), "{said}");
    assert!(said.ends_with("SAID Some startup files aren't finished: Spare. Run this in a terminal: c\n"), "{said}");
    assert_eq!(s.list(), LEFT);
    assert!(read(&s.d.p("home/.local/state/labyrinth/first-components.tries")).starts_with("0 "));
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
    let failed =
        "SAID Couldn't install Alpha: Trying again the next two times you sign in. Details: journalctl -u labyrinth-first-install. \
         You can also install it in Agora.";
    assert!(said[2].starts_with(failed), "{said:?}");
    // a reconnect in the same session
    assert_eq!(s.run(), (0, vec![]));
    assert_eq!(s.sign_in()[1], ASK);
}

#[test]
fn a_refused_password_installs_nothing() {
    let s = Session::new(BOTH);
    write(&s.d.p("refused"), "");
    let (rc, said) = s.run();
    assert_eq!((rc, said.len()), (0, 3), "{said:?}");
    assert!(said[2].starts_with("SAID Couldn't install Alpha, Beta: No password was entered. Trying again"), "{said:?}");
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
            "SAID Installing what you chose: Enter your password now, and leave your computer on",
            ASK,
            "SAID One more step: Enter your password once more",
            "APPS install beta",
            "SAID Couldn't install Beta: Trying again the next two times you sign in",
        ]
    );
    assert!(said[0].contains(" Installing updates and Alpha, Beta. "), "{said:?}");
    assert!(said[2].ends_with(" Beta will be built on your computer."), "{said:?}");
    assert!(said[4].contains(" Details: ~/.local/state/labyrinth/first-components.log."), "{said:?}");
    // the next sign-in: only what is left, on a system brought up to date again
    std::fs::remove_file(s.d.p("run/labyrinth-first-components.failed")).unwrap();
    std::fs::remove_file(s.d.p("broken")).unwrap();
    let (rc, said) = s.run();
    assert_eq!((rc, said.len()), (0, 5), "{said:?}");
    assert!(said[0].contains(" Installing updates and Beta. "), "{said:?}");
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
fn a_list_of_the_old_program_goes_when_its_log_says_that_it_was_done() {
    // that program could not remove the list, whose folder is root's, so a list alone says nothing
    let done =
        format!("{STEAM_LOG}==> hardware setup done (nvidia=1, other graphics=0, maker=unknown)\n\nSteam and Proton: Start Steam once.\n");
    // it asked at every sign-in afterwards: a box closed then undoes nothing
    let closed = format!("{done}{}error: step failed (exit 126); stopping\n", STEAM_LOG.split_inclusive("steam\n").nth(1).unwrap());
    for log in [&done, &closed] {
        let s = Session::new(STEAM);
        write(&s.d.p("installed"), "steam\n");
        s.old_log(log);
        assert_eq!(s.run(), (0, vec![]), "{log}");
        assert!(!exists(&s.d.p("list.json")));
    }
}

#[test]
fn a_set_up_that_may_be_missing_is_finished() {
    let failed = format!("{STEAM_LOG}error: step failed (exit 1); stopping\n");
    // labyrinth-hardware-setup ended well all the same then
    let no_driver = format!(
        "{STEAM_LOG}==> could not install them (no internet?): nothing is removed, and the next start tries again\n==> hardware setup \
         done (nvidia=1, other graphics=0, maker=unknown)\n\nSteam and Proton: Start Steam once.\n"
    );
    // 1.0.0 knew no set-up for Steam
    let older = "==> install 6 package(s) with pacman\n    pacman -S steam\n\nSteam and Proton: Start Steam once.\n";
    let failed_then_older = format!("{failed}{older}");
    let done = format!("{STEAM_LOG}\nSteam and Proton: Start Steam once.\n");
    for (list, log) in [
        (STEAM.to_string(), failed.as_str()),
        (STEAM.to_string(), STEAM_LOG), // cut there
        (STEAM.to_string(), no_driver.as_str()),
        (STEAM.to_string(), older),
        (STEAM.to_string(), failed_then_older.as_str()),
        (STEAM.to_string(), ""),
        // the service's own, whatever the older program did
        (r#"{"user": "ada", "components": ["steam"], "begun": true, "builds": []}"#.to_string(), done.as_str()),
    ] {
        let s = Session::new(&list);
        write(&s.d.p("installed"), "steam\n");
        if !log.is_empty() {
            s.old_log(log);
        }
        let (rc, said) = s.run();
        assert_eq!((rc, said.len()), (0, 3), "{list} {log}: {said:?}");
        assert!(said[0].contains("Installing updates and finishing the setup of Steam and Proton."), "{said:?}");
        assert_eq!(said[1], ASK);
        assert_eq!(said[2], "SAID Installed: Steam and Proton is ready.");
    }
}

#[test]
fn every_command_of_a_set_up_counts() {
    let s = Session::new(r#"{"user": "ada", "components": ["razer"]}"#);
    write(&s.d.p("installed"), "openrazer\n");
    s.old_log("==> start input-remapper.service\n    sudo systemctl enable --now input-remapper.service\n\nRazer: Log out and in once.\n");
    assert_eq!(s.sign_in()[1], ASK, "nobody was added to the group");
}

#[test]
fn nobody_is_asked_without_end_and_the_last_word_says_how_to_get_it() {
    // a part that was removed in Agora since, or is not wanted any more
    let s = Session::new(ALPHA);
    write(&s.d.p("refused"), "");
    let said: Vec<Vec<String>> = (0..4).map(|_| s.sign_in()).collect();
    let no = "SAID Couldn't install Alpha: No password was entered.";
    let last = "SAID Couldn't install Alpha: Not trying again. You can install it in Agora at any time.";
    assert_eq!(
        said[0][1..],
        [
            ASK.to_string(),
            format!(
                "{no} Trying again the next two times you sign in. You can also install it in \
                                                        Agora."
            )
        ]
    );
    assert_eq!(
        said[1][1..],
        [ASK.to_string(), format!("{no} Trying once more the next time you sign in. You can also install it in Agora.")]
    );
    assert_eq!(said[2][1..], [ASK.to_string(), last.to_string()]);
    assert_eq!(said[3], Vec::<String>::new());
    assert!(!exists(&s.d.p("list.json")));
}

#[test]
fn a_set_up_that_is_let_go_is_named_with_the_command_for_it() {
    let s = Session::new(r#"{"user": "ada", "components": ["steam", "alpha"], "begun": true}"#);
    write(&s.d.p("installed"), "steam\nalpha-pkg\n");
    write(&s.d.p("refused"), "");
    s.sign_in();
    let said = s.sign_in();
    assert!(said[0].contains("finishing the setup of Steam and Proton."), "Alpha has none: {said:?}");
    let last = s.sign_in();
    assert_eq!(last[2..], [STEAM_OPEN]);
    assert!(!exists(&s.d.p("list.json")));
}

#[test]
fn a_session_that_ends_with_the_box_open_counts_and_leaves_the_last_word_to_the_next() {
    let s = Session::new(ALPHA);
    let root = s.d.p("");
    // the desktop goes, and this program with it
    stub(&s.d.p("bin"), "pkexec", &format!("echo \"PASSWORD $*\" >> {root}said; kill -KILL $PPID"));
    for _ in 0..3 {
        let _ = std::fs::remove_file(s.d.p("said"));
        assert_eq!(s.start().status.code(), None);
        assert!(read(&s.d.p("said")).ends_with(&format!("{ASK}\n")));
        assert!(exists(&s.d.p("list.json")));
    }
    let last = "SAID Couldn't install Alpha: Not trying again. You can install it in Agora at any time.";
    assert_eq!(s.sign_in(), [last], "nobody is asked a fourth time");
    assert_eq!((s.sign_in(), exists(&s.d.p("list.json"))), (vec![], false));
}

#[test]
fn a_sign_in_with_the_right_password_is_no_try_unless_something_fails() {
    // two sign-ins without the password, and at the third the session ends while the service works
    let third = |list: &str| {
        let s = Session::new(list);
        write(&s.d.p("refused"), "");
        for _ in 0..2 {
            s.sign_in();
        }
        std::fs::remove_file(s.d.p("refused")).unwrap();
        let _ = std::fs::remove_file(s.d.p("run/labyrinth-first-components.failed"));
        let (root, systemctl) = (s.d.p(""), read(&s.d.p("bin/systemctl")));
        // (the first look is the one before the box)
        stub(&s.d.p("bin"), "systemctl", &format!("read -r s < {root}state; [ \"$s\" = active ] && kill -KILL $PPID; echo ActiveState=$s"));
        assert_eq!(s.start().status.code(), None);
        assert!(read(&s.d.p("said")).ends_with(&format!("{ASK}\n")));
        stub(&s.d.p("bin"), "systemctl", systemctl.split_once('\n').unwrap().1);
        s
    };
    // a restart ended the download
    let s = third(ALPHA);
    assert_eq!(s.sign_in()[1..], [ASK, "SAID Installed: Alpha is ready."]);
    // the service has done its part, and nobody was asked for the build yet
    let s = third(BOTH);
    write(&s.d.p("list.json"), LEFT);
    write(&s.d.p("left"), LEFT);
    let said = s.sign_in();
    assert!(said[1] == ASK && said[2].starts_with("SAID One more step") && said[4].contains("Beta is ready"), "{said:?}");
    // it still works at the next sign-in, and then it fails: that is the third
    let s = third(ALPHA);
    write(&s.d.p("left"), &format!("{ALPHA}\n"));
    let _ = std::fs::remove_file(s.d.p("said"));
    s.start();
    let last = "SAID Couldn't install Alpha: Not trying again. You can install it in Agora at any time. Details: journalctl -u \
         labyrinth-first-install.";
    assert_eq!(read(&s.d.p("said")).trim_end(), last);
}

#[test]
fn a_last_word_that_nobody_can_have_read_is_said_again() {
    let s = Session::new(ALPHA);
    std::fs::create_dir_all(s.d.p("home/.local/state/labyrinth")).unwrap();
    write(&s.d.p("home/.local/state/labyrinth/first-components.tries"), &format!("3 {}\n", read("/etc/machine-id").trim_end()));
    let last = "SAID Couldn't install Alpha: Not trying again. You can install it in Agora at any time.";
    // signed out while it is on the screen
    let mut child = s.command().env("LABYRINTH_FIRST_COMPONENTS_SETTLE", "3").stdout(Stdio::null()).spawn().unwrap();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !read(&s.d.p("said")).ends_with('\n') && std::time::Instant::now() < end {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!((read(&s.d.p("said")).trim_end(), s.list().as_str()), (last, ALPHA));
    assert_eq!(s.sign_in(), [last]);
    assert!(!exists(&s.d.p("list.json")));
}

#[test]
fn a_last_word_that_no_desktop_took_is_said_again() {
    let s = Session::new(ALPHA);
    write(&s.d.p("refused"), "");
    for _ in 0..2 {
        s.sign_in();
    }
    // the panel, which shows them, does not run
    let notify = std::fs::read_to_string(s.d.p("bin/notify-send")).unwrap();
    stub(&s.d.p("bin"), "notify-send", "exit 1");
    s.sign_in();
    s.sign_in();
    assert!(!s.list().is_empty());
    stub(&s.d.p("bin"), "notify-send", notify.split_once('\n').unwrap().1);
    assert_eq!(s.sign_in(), ["SAID Couldn't install Alpha: Not trying again. You can install it in Agora at any time."]);
    assert!(!exists(&s.d.p("list.json")));
}

#[test]
fn nobody_is_asked_when_it_cannot_be_counted() {
    let s = Session::new(ALPHA);
    // no folder can be made in this home
    write(&s.d.p("home"), "");
    assert_eq!(s.start().status.code(), Some(0));
    let why = "Couldn't save the number of tries in ~/.local/state/labyrinth.";
    let said = format!("SAID Couldn't install Alpha: Not trying again. You can install it in Agora at any time. {why}");
    assert_eq!(read(&s.d.p("said")).trim_end(), said);
    assert!(!exists(&s.d.p("list.json")));
    // what is there and not set up is named with it too
    let s = Session::new(STEAM);
    write(&s.d.p("installed"), "steam\n");
    write(&s.d.p("home"), "");
    s.start();
    assert_eq!(read(&s.d.p("said")).trim_end(), format!("{STEAM_OPEN} {why}"));
}

/// The user, or a program of theirs, can empty the list, and only root can take it away.
#[test]
fn a_list_that_somebody_emptied_is_not_called_ready() {
    let s = Session::new(r#"{"user": "ada", "components": ["steam", "alpha", "beta"]}"#);
    let root = s.d.p("");
    stub(&s.d.p("bin"), "pkexec", &format!("echo \"PASSWORD $*\" >> {root}said; : > {root}list.json"));
    write(&s.d.p("installed"), "steam\nalpha-pkg\n");
    let said = s.sign_in();
    let beta = "SAID Couldn't install Beta: Not trying again. You can install it in Agora at any time. Details: journalctl -u \
         labyrinth-first-install.";
    assert_eq!(said[2..], [beta, STEAM_OPEN]);
    assert_eq!((s.sign_in(), exists(&s.d.p("list.json"))), (vec![], false));
    // what is there and has no set-up is ready all the same
    write(&s.d.p("list.json"), ALPHA);
    write(&s.d.p("installed"), "base\n");
    stub(&s.d.p("bin"), "pkexec", &format!("echo \"PASSWORD $*\" >> {root}said; : > {root}list.json; echo alpha-pkg >> {root}installed"));
    assert_eq!(s.sign_in()[2], "SAID Installed: Alpha is ready.");
}

/// pkexec ends then as it does for a refused password, and says why.
#[test]
fn a_session_in_which_nothing_can_ask_for_a_password_is_no_try() {
    let no_agent = "[ \"$1\" = --disable-internal-agent ] && why='executing command as another user: No authentication agent found.'\n\
                    echo \"Error ${why:-creating textual authentication agent: no /dev/tty}\" >&2; exit 127";
    let how = "(the password box didn't open; you'll be asked again the next time you sign in)";
    let s = Session::new(BOTH);
    let (root, pkexec) = (s.d.p(""), read(&s.d.p("bin/pkexec")));
    let sign_in = |s: &Session| {
        for f in ["said", "run/labyrinth-first-components.failed"] {
            let _ = std::fs::remove_file(s.d.p(f));
        }
        assert_eq!(s.start().status.code(), Some(0));
        read(&s.d.p("said")).lines().map(String::from).collect::<Vec<_>>()
    };
    stub(&s.d.p("bin"), "pkexec", no_agent);
    for _ in 0..4 {
        assert_eq!(
            sign_in(&s)[1..],
            [format!("SAID Couldn't install Alpha, Beta: Run this in a terminal: labyrinth-apps install alpha beta {how}")]
        );
        assert!(s.start().stdout.is_empty(), "said once in a session");
    }
    // one that comes up a little later is waited for
    stub(&s.d.p("bin"), "pkexec", &format!("[ -e {root}up ] || {{ : > {root}up\n{no_agent}; }}\n{}", pkexec.split_once('\n').unwrap().1));
    assert_eq!(sign_in(&s)[1..], [ASK, "SAID Installed: Alpha, Beta are ready."]);
    let s = Session::new(STEAM);
    write(&s.d.p("installed"), "steam\n");
    stub(&s.d.p("bin"), "pkexec", no_agent);
    let open = format!("SAID Couldn't finish setting up Steam and Proton: Run this in a terminal: run0 labyrinth-apps setup steam {how}");
    assert_eq!(sign_in(&s)[1..], [open]);
}

/// The password was right, but systemd starts nothing any more.
#[test]
fn a_password_given_when_the_shutdown_has_begun_is_no_try() {
    let s = Session::new(ALPHA);
    let root = s.d.p("");
    let pkexec = read(&s.d.p("bin/pkexec"));
    stub(&s.d.p("bin"), "pkexec", &format!("echo \"PASSWORD $*\" >> {root}said; : > {root}down; exit 1"));
    for _ in 0..4 {
        let _ = std::fs::remove_file(s.d.p("down"));
        assert_eq!(s.sign_in()[1..], [ASK]);
    }
    std::fs::remove_file(s.d.p("down")).unwrap();
    // the same end without a shutdown is one
    stub(&s.d.p("bin"), "pkexec", "exit 1");
    assert!(s.sign_in()[1].contains("Trying again the next two times you sign in"));
    stub(&s.d.p("bin"), "pkexec", pkexec.split_once('\n').unwrap().1);
    assert_eq!(s.sign_in()[1..], [ASK, "SAID Installed: Alpha is ready."]);
}

#[test]
fn a_build_that_cannot_be_logged_is_a_failure_like_any() {
    let s = Session::new(BOTH);
    write(&s.d.p("left"), LEFT);
    std::fs::create_dir_all(s.d.p("home/.local/state/labyrinth/first-components.log")).unwrap();
    assert_eq!(s.start().status.code(), Some(0));
    let said = read(&s.d.p("said"));
    assert!(said.lines().next_back().unwrap().starts_with("SAID Couldn't install Beta: Trying again"), "{said}");
}

#[test]
fn a_build_that_keeps_failing_ends_too() {
    let s = Session::new(BOTH);
    write(&s.d.p("left"), LEFT);
    write(&s.d.p("broken"), "");
    let last: Vec<String> = (0..3).map(|_| s.sign_in().pop().unwrap()).collect();
    assert!(last[1].starts_with("SAID Couldn't install Beta: Trying once more"), "{last:?}");
    assert!(last[2].starts_with("SAID Couldn't install Beta: Not trying again."), "{last:?}");
}

/// systemd ends the service at once, and the session only when the last program of the desktop is gone.
#[test]
fn a_restart_that_the_session_outlives_for_a_moment_is_no_try() {
    let s = Session::new(BOTH);
    write(&s.d.p("down"), "");
    // stopped in the update, and stopped with a part that is still to be built: no box comes up now
    for left in [&format!("{BOTH}\n"), LEFT] {
        write(&s.d.p("left"), left);
        for _ in 0..3 {
            let said = s.sign_in();
            assert_eq!((said.len(), said[1].as_str()), (2, ASK), "{said:?}");
        }
    }
    std::fs::remove_file(s.d.p("down")).unwrap();
    write(&s.d.p("left"), "");
    assert_eq!(s.sign_in()[1..], [ASK, "SAID Installed: Beta is ready."]);
}

/// The service counts what fails, on the list: the session that asked may be over by then. One sign-in is one try all the same.
#[test]
fn what_fails_after_the_sign_out_is_counted_too() {
    let list = |failed: u32| {
        format!("{{\"user\": \"ada\", \"components\": [\"alpha\"], \"begun\": true, \"builds\": [], \"failed\": {failed}}}\n")
    };
    let s = Session::new(&list(3));
    assert_eq!(s.sign_in(), ["SAID Couldn't install Alpha: Not trying again. You can install it in Agora at any time."]);
    assert_eq!((s.sign_in(), exists(&s.d.p("list.json"))), (vec![], false));
    let s = Session::new(&list(1));
    write(&s.d.p("left"), &list(2));
    assert!(s.sign_in()[2].starts_with("SAID Couldn't install Alpha: Trying once more"));
    // the box is closed at the next one: together three
    write(&s.d.p("refused"), "");
    assert!(s.sign_in()[2].starts_with("SAID Couldn't install Alpha: Not trying again."));
    // a part failed and the build after it as well
    let s = Session::new(BOTH);
    write(&s.d.p("broken"), "");
    let both = "{\"user\": \"ada\", \"components\": [\"alpha\", \"beta\"], \"begun\": true, \"builds\": [\"beta\"], \"failed\": 1}\n";
    write(&s.d.p("left"), both);
    let said = s.sign_in();
    assert!(said.last().unwrap().contains("Trying again the next two times you sign in"), "{said:?} {}", s.list());
}

/// The box for what is built comes after the long update, and is the one that is left open.
#[test]
fn a_session_that_ends_with_the_builds_box_open_counts() {
    let s = Session::new(BOTH);
    write(&s.d.p("left"), LEFT);
    let (root, apps) = (s.d.p(""), read(&s.d.p("bin/labyrinth-apps")));
    let left_open = || {
        stub(&s.d.p("bin"), "labyrinth-apps", &format!("echo \"APPS $*\" >> {root}said; kill -KILL $PPID"));
        let _ = std::fs::remove_file(s.d.p("said"));
        write(&s.d.p("state"), "inactive\n");
        assert_eq!(s.start().status.code(), None);
        assert!(read(&s.d.p("said")).ends_with("APPS install beta\n"));
    };
    // twice, and then the password: that is none
    (0..2).for_each(|_| left_open());
    stub(&s.d.p("bin"), "labyrinth-apps", apps.split_once('\n').unwrap().1);
    assert!(s.sign_in().last().unwrap().starts_with("SAID Installed: Beta is ready."));
    write(&s.d.p("list.json"), BOTH);
    (0..3).for_each(|_| left_open());
    assert_eq!(s.sign_in(), ["SAID Couldn't install Beta: Not trying again. You can install it in Agora at any time."]);
}

#[test]
fn a_list_that_the_user_cannot_empty_is_not_asked_for_anew() {
    if unsafe { libc::geteuid() } == 0 {
        return; // CI's container: root can
    }
    let s = Session::new(ALPHA);
    std::fs::create_dir(s.d.p("roots")).unwrap();
    std::fs::rename(s.d.p("list.json"), s.d.p("roots/list.json")).unwrap();
    let mode = |path: &str, mode| std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(mode)).unwrap();
    mode(&s.d.p("roots/list.json"), 0o444);
    mode(&s.d.p("roots"), 0o555);
    write(&s.d.p("refused"), "");
    for asked in [true, true, true, false, false] {
        let _ = std::fs::remove_file(s.d.p("said"));
        let _ = std::fs::remove_file(s.d.p("run/labyrinth-first-components.failed"));
        s.command().env("LABYRINTH_FIRST_COMPONENTS", s.d.p("roots/list.json")).output().unwrap();
        assert_eq!(read(&s.d.p("said")).contains(ASK), asked);
    }
    mode(&s.d.p("roots"), 0o755);
}

#[test]
fn the_count_of_another_installation_is_not_this_ones() {
    // /home was kept when the computer was installed again
    let s = Session::new(ALPHA);
    std::fs::create_dir_all(s.d.p("home/.local/state/labyrinth")).unwrap();
    write(&s.d.p("home/.local/state/labyrinth/first-components.tries"), "3 0123456789abcdef0123456789abcdef\n");
    write(&s.d.p("refused"), "");
    assert!(s.sign_in()[2].contains("the next two times you sign in"));
}

#[test]
fn a_start_that_still_waits_is_not_asked_for_again() {
    let s = Session::new(ALPHA);
    let root = s.d.p("");
    let systemctl = std::fs::read_to_string(s.d.p("bin/systemctl")).unwrap();
    let waits = format!(
        "if [ -e {root}job ]; then /usr/bin/rm {root}job; echo active > {root}state; echo ActiveState=inactive; echo Job=77; exit; fi"
    );
    stub(&s.d.p("bin"), "systemctl", &format!("{waits}\n{}", systemctl.split_once('\n').unwrap().1));
    write(&s.d.p("job"), "");
    assert_eq!(s.run(), (0, vec!["SAID Installed: Alpha is ready.".to_string()]));
}

#[test]
fn a_list_that_only_says_whether_something_is_built_is_asked_for_once_more() {
    // as the program before this one left it: signed out before the password for the build
    let s = Session::new(&LEFT.replace("\"builds\": [\"beta\"]", "\"builds\": true"));
    assert!(s.list().contains("\"builds\": true"));
    write(&s.d.p("left"), LEFT);
    let said = s.sign_in();
    assert_eq!((said[1].as_str(), said[3].as_str(), said[4].as_str()), (ASK, "APPS install beta", "SAID Installed: Beta is ready."));
    assert!(!exists(&s.d.p("list.json")));
}

#[test]
fn what_failed_in_one_part_does_not_keep_another_from_being_built() {
    let s = Session::new(r#"{"user": "ada", "components": ["steam", "beta"]}"#);
    write(&s.d.p("left"), "{\"user\": \"ada\", \"components\": [\"steam\", \"beta\"], \"begun\": true, \"builds\": [\"beta\"]}\n");
    write(&s.d.p("installed"), "steam\n");
    let root = s.d.p("");
    stub(&s.d.p("bin"), "labyrinth-apps", &format!("echo \"APPS $*\" >> {root}said; echo beta-aur >> {root}installed"));
    let said = s.sign_in();
    assert_eq!((said.len(), said[3].as_str()), (5, "APPS install beta"), "{said:?}");
    let open = "SAID Couldn't finish setting up Steam and Proton: Trying again the next two times you sign in. Details: journalctl";
    assert!(said[4].starts_with(open), "{said:?}");
    assert!(exists(&s.d.p("list.json")));
}

#[test]
fn a_service_that_keeps_failing_ends_too_and_a_new_list_is_counted_anew() {
    let s = Session::new(r#"{"user": "ada", "components": ["steam", "beta"]}"#);
    // the packages came in, the set-up fails every time
    write(&s.d.p("left"), "{\"user\": \"ada\", \"components\": [\"steam\", \"beta\"], \"begun\": true, \"builds\": []}\n");
    s.sign_in();
    write(&s.d.p("installed"), "steam\n");
    assert!(s.sign_in()[2].starts_with("SAID Couldn't install Steam and Proton, Beta: Trying once more"));
    // each with its own way to get it
    assert_eq!(
        s.sign_in()[2..],
        [
            "SAID Couldn't install Beta: Not trying again. You can install it in Agora at any time. Details: journalctl -u \
             labyrinth-first-install.",
            STEAM_OPEN,
        ]
    );
    write(&s.d.p("list.json"), ALPHA);
    write(&s.d.p("refused"), "");
    assert!(s.sign_in()[2].contains("the next two times you sign in"));
}

#[test]
fn a_part_that_the_update_does_not_know_any_more_is_not_called_ready() {
    let s = Session::new(BOTH);
    let without = COMPONENTS.replace("\"id\": \"beta\"", "\"id\": \"gone\"");
    write(&s.d.p("new.json"), &without);
    let root = s.d.p("");
    stub(
        &s.d.p("bin"),
        "pkexec",
        &format!("echo \"PASSWORD $*\" >> {root}said; /usr/bin/cp {root}new.json {root}components.json; /usr/bin/rm {root}list.json"),
    );
    assert_eq!(s.sign_in()[2], "SAID Installed: Alpha is ready.");
}

#[test]
fn a_service_that_was_stopped_is_no_success() {
    // systemd calls it one; the list knows better, with only builds on it too
    for (left, name) in
        [(BOTH, "Alpha, Beta"), (ALPHA, "Alpha"), (r#"{"user": "ada", "components": ["beta"], "begun": true, "builds": []}"#, "Beta")]
    {
        let s = Session::new(BOTH);
        write(&s.d.p("left"), &format!("{left}\n"));
        let (_, said) = s.run();
        assert_eq!(said.len(), 3, "{said:?}");
        assert!(said[2].starts_with(&format!("SAID Couldn't install {name}: Trying again")), "{said:?}");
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
