//! The day's logic with a VM that is made up: each step that can fail, and each reason for which nothing is known.

use super::*;
use crate::shell::Said;

/// A VM that answers each script as it should, but for the changes: (disk, a word of the script, answer).
#[derive(Default)]
struct Fake {
    wrong: Vec<(&'static str, &'static str, Wrong)>,
    /// The disk it runs from, and whether the update is on it.
    on: Option<String>,
    updated: bool,
    /// Whether it started again since then.
    again: bool,
    did: Vec<String>,
    dark: Vec<&'static str>,
    silent: Vec<&'static str>,
    offline: bool,
    /// Nothing waits.
    current: bool,
    no_whole: bool,
}

#[derive(Clone)]
enum Wrong {
    Says(i32, &'static str),
    Trouble(Trouble),
}

const BEFORE: &str = "greetd 1-1\nmesa 3-1\nzlib 1-1\n";
const AFTER: &str = "greetd 2-1\nmesa 3-1\nzlib 1-1\n";

impl Fake {
    fn with(disk: &'static str, script: &'static str, wrong: Wrong) -> Fake {
        Fake { wrong: vec![(disk, script, wrong)], ..Fake::default() }
    }
    fn and(mut self, disk: &'static str, script: &'static str, wrong: Wrong) -> Fake {
        self.wrong.push((disk, script, wrong));
        self
    }
    fn name(d: &Disk) -> String {
        d.image.file_stem().unwrap().to_string_lossy().into_owned()
    }
    fn wrong_at(&self, what: &str) -> Option<Wrong> {
        let on = self.on.clone().unwrap_or_default();
        self.wrong.iter().find(|(d, s, _)| on.starts_with(d) && what.contains(s)).map(|w| w.2.clone())
    }
}

impl Guest for Fake {
    fn install(&mut self, _iso: &Path, disk: &Disk) -> Result<(), Trouble> {
        self.did.push(format!("install {}", Self::name(disk)));
        match self.wrong_at("INSTALL") {
            Some(Wrong::Trouble(t)) => Err(t),
            _ => Ok(()),
        }
    }
    fn fork(&mut self, from: &Disk, to: &Disk) -> Result<(), Trouble> {
        self.did.push(format!("fork {} {}", Self::name(from), Self::name(to)));
        Ok(())
    }
    fn whole(&mut self, from: &Disk, to: &Disk) -> Result<(), Trouble> {
        self.did.push(format!("keep {} {}", Self::name(from), Self::name(to)));
        if self.no_whole {
            return Err(Trouble::Computer("no room".into()));
        }
        Ok(())
    }
    fn start(&mut self, disk: &Disk) -> Result<(), Trouble> {
        assert!(self.on.is_none(), "one VM at a time");
        self.on = Some(Self::name(disk));
        (self.updated, self.again) = (Self::name(disk).starts_with("older"), false);
        match self.wrong_at("START") {
            Some(Wrong::Trouble(t)) => Err(t),
            _ => Ok(()),
        }
    }
    fn restart(&mut self) -> Result<(), Trouble> {
        assert!(self.on.is_some());
        self.again = true;
        match self.wrong_at("RESTART") {
            Some(Wrong::Trouble(t)) => Err(t),
            _ => Ok(()),
        }
    }
    fn stop(&mut self) -> Result<(), Trouble> {
        let wrong = self.wrong_at("STOP");
        self.on = None;
        match wrong {
            Some(Wrong::Trouble(t)) => Err(t),
            _ => Ok(()),
        }
    }
    fn ask(&mut self, script: &str, _limit: Duration) -> Result<Said, Trouble> {
        let on = self.on.clone().expect("a running VM");
        self.updated |= script == UPDATE;
        if let Some(w) = self.wrong_at(script) {
            return match w {
                Wrong::Says(code, text) => Ok(Said { code, text: text.into() }),
                Wrong::Trouble(t) => Err(t),
            };
        }
        let text = match script {
            "pacman -Q" => [BEFORE, AFTER][usize::from(self.updated)],
            PENDING if self.current => "",
            PENDING => "greetd 2-1\n",
            HEALTH => "service known-bad.service\n",
            STARTED if on.starts_with("older") && self.again => "an older version runs\non its usual kernel\n",
            STARTED => "the system itself runs\non its usual kernel\n",
            _ => "",
        };
        Ok(Said { code: 0, text: text.into() })
    }
    fn type_text(&mut self, text: &str) -> Result<(), Trouble> {
        assert_eq!(text, "test-password\n");
        Ok(())
    }
    fn screen(&mut self, name: &str, _limit: Duration) -> Result<bool, Trouble> {
        Ok(!self.dark.contains(&name))
    }
    fn online(&mut self) -> bool {
        !self.offline
    }
    fn heard_the_tone(&mut self) -> bool {
        !self.silent.iter().any(|d| self.on.as_deref() == Some(d))
    }
}

/// A check with a kept disk; `last_good` is what was installed before.
fn check(guest: &mut Fake) -> (Report, String) {
    checked(guest, "kept", false, None)
}

fn checked(guest: &mut Fake, name: &str, anew: bool, extra: Option<String>) -> (Report, String) {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let work = std::env::temp_dir().join(format!("daily-day-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&work).unwrap();
    let kept = Disk::named(&work, "kept");
    for f in [&kept.image, &kept.vars] {
        std::fs::write(f, "x").unwrap();
    }
    let files = Files { work: work.clone(), kept: Disk::named(&work, name), image: anew.then(|| "x.iso".into()) };
    let mut said = String::new();
    let report = Day {
        guest: &mut *guest,
        files: &files,
        last_good: installed(BEFORE).unwrap(),
        extra,
        anew,
        say: &mut |s| said += &format!("{s}\n"),
    }
    .check(7);
    assert!(guest.on.is_none(), "no VM is left running");
    std::fs::remove_dir_all(&work).unwrap();
    // what was found can always be passed on
    assert_eq!(Report::from_json(&report.to_json()).unwrap(), report);
    (report, said)
}

fn gone() -> Wrong {
    Wrong::Trouble(Trouble::Guest("no answer".into()))
}

#[test]
fn a_good_day_is_kept_for_tomorrow() {
    let mut g = Fake::default();
    let (r, said) = check(&mut g);
    assert_eq!(r.outcome, Outcome::Passed, "{said}");
    assert_eq!(r.packages, installed(AFTER).unwrap());
    assert_eq!(r.new.iter().collect::<Vec<_>>(), ["greetd"]);
    assert_eq!(g.did, ["fork kept ready", "fork ready try-1", "fork try-1 older-1", "keep try-1 kept"]);
}

#[test]
fn a_disk_that_cannot_be_kept_does_not_make_the_updates_bad() {
    let (r, said) = check(&mut Fake { no_whole: true, ..Fake::default() });
    assert_eq!(r.outcome, Outcome::Passed);
    assert!(said.contains("not kept"), "{said}");
}

#[test]
fn what_fails_twice_at_one_step_has_failed() {
    let no = Wrong::Says(1, "");
    for (script, wrong, step) in [
        (UPDATE, Wrong::Says(1, "error: failed to commit transaction\n"), Step::Update),
        (UPDATE, gone(), Step::Update),
        ("RESTART", gone(), Step::Restart),
        (STARTED, Wrong::Says(1, "no login screen\n"), Step::LoginScreen),
        (DESKTOP, no.clone(), Step::Desktop),
        (WINDOW, no.clone(), Step::Window),
        (NETWORK, no.clone(), Step::Network),
        ("pw-play", no.clone(), Step::Sound),
        (HEALTH, Wrong::Says(0, "service known-bad.service\nservice sshd.service\nfault AppArmor\n"), Step::Services),
        (HEALTH, Wrong::Says(0, "service known-bad.service\nfault AppArmor\n"), Step::SelfCheck),
    ] {
        let mut g = Fake::with("try", script, wrong);
        let (r, said) = check(&mut g);
        assert_eq!(r.outcome, Outcome::Failed(step), "{said}");
        assert_eq!(r.new.iter().collect::<Vec<_>>(), ["greetd"], "also when the update itself did not end");
        assert!(g.did.iter().all(|d| !d.starts_with("keep")), "{:?}", g.did);
        assert!(g.did.contains(&"fork ready try-2".to_string()));
    }
    let dark = |names: &[&'static str]| check(&mut Fake { dark: names.to_vec(), ..Fake::default() }).0.outcome;
    assert_eq!(dark(&["try-1-login", "try-2-login"]), Outcome::Failed(Step::LoginScreen));
    assert_eq!(dark(&["try-1-desktop", "try-2-desktop"]), Outcome::Failed(Step::Desktop));
    let mut g = Fake { silent: vec!["try-1", "try-2"], ..Fake::default() };
    assert_eq!(check(&mut g).0.outcome, Outcome::Failed(Step::Sound));
}

#[test]
fn the_tidying_leaves_what_the_older_version_needs() {
    let notes: Vec<&str> = OLDER.split(|c: char| c.is_whitespace() || "\"()".contains(c)).filter(|w| w.starts_with("/var/log/")).collect();
    assert_eq!(notes, ["/var/log/daily-check-pre"]);
    assert!(UPDATE.contains(&format!(">{}", notes[0])));
    assert!(!TIDY.lines().any(|l| !l.starts_with('#') && l.contains(notes[0])), "it runs before the older version is started");
}

/// A boot menu goes on with what does start: the other kernel, or a version from before the update.
#[test]
fn something_else_that_starts_is_not_the_updated_system() {
    for says in ["the system itself runs\non the kernel 6.18.2-lts\n", "an older version runs\non its usual kernel\n"] {
        for disk in ["try", "older"] {
            let (r, said) = check(&mut Fake::with(disk, STARTED, Wrong::Says(0, says)));
            assert_eq!(r.outcome, Outcome::Failed(Step::Restart), "{disk} {said}");
        }
        let (r, _) = check(&mut Fake::with("ready", STARTED, Wrong::Says(0, says)));
        assert_eq!(r.outcome, Outcome::NotChecked(Why::Install));
    }
}

#[test]
fn the_older_version_has_to_start() {
    for wrong in [Wrong::Says(1, "no older version in the boot menu\n"), gone()] {
        assert_eq!(check(&mut Fake::with("older", OLDER, wrong)).0.outcome, Outcome::Failed(Step::OlderVersion));
    }
    assert_eq!(check(&mut Fake::with("older", "RESTART", gone())).0.outcome, Outcome::Failed(Step::OlderVersion));
    let itself = Wrong::Says(0, "the system itself runs\non its usual kernel\n");
    let (r, said) = check(&mut Fake::with("older", STARTED, itself));
    assert_eq!(r.outcome, Outcome::Failed(Step::OlderVersion), "{said}");
    // the updated system's second start
    assert_eq!(check(&mut Fake::with("older", "START", gone())).0.outcome, Outcome::Failed(Step::Restart));
}

#[test]
fn a_screen_that_stays_dark_and_a_system_that_does_not_switch_off() {
    let dark = Fake { dark: vec!["try-1-older", "try-2-older"], ..Fake::default() };
    for (mut g, step) in [
        (dark, Step::OlderVersion),
        (Fake::with("try", "STOP", gone()), Step::Restart),
        (Fake::with("older", "STOP", gone()), Step::OlderVersion),
    ] {
        let (r, said) = check(&mut g);
        assert_eq!(r.outcome, Outcome::Failed(step), "{said}");
    }
}

#[test]
fn without_an_update_there_is_no_version_from_before_it() {
    let mut g = Fake { current: true, ..Fake::with("older", OLDER, Wrong::Says(1, "")) };
    assert_eq!(check(&mut g).0.outcome, Outcome::Passed);
    assert!(g.did.iter().all(|d| !d.contains("older")), "{:?}", g.did);
}

#[test]
fn a_computer_that_is_offline_itself() {
    let mut g = Fake { offline: true, ..Fake::with("try", NETWORK, Wrong::Says(1, "")) };
    assert_eq!(check(&mut g).0.outcome, Outcome::NotChecked(Why::Computer));
}

#[test]
fn one_failure_alone_says_nothing() {
    let once = check(&mut Fake::with("try-1", WINDOW, Wrong::Says(1, ""))).0;
    assert_eq!(once.outcome, Outcome::NotChecked(Why::Unsteady));
    let mut g = Fake::with("try-1", WINDOW, Wrong::Says(1, "")).and("try-2", NETWORK, Wrong::Says(1, ""));
    assert_eq!(check(&mut g).0.outcome, Outcome::NotChecked(Why::Unsteady));
    assert!(g.did.iter().all(|d| !d.starts_with("keep")));
}

#[test]
fn what_is_not_the_updates_fault_is_not_checked() {
    let computer = || Wrong::Trouble(Trouble::Computer("QEMU ended".into()));
    for (disk, script, wrong, why) in [
        ("ready", "START", gone(), Why::Install),
        ("ready", STARTED, Wrong::Says(1, "no login screen\n"), Why::Install),
        ("ready", NETWORK, Wrong::Says(1, ""), Why::Install),
        ("ready", DOWNLOAD, Wrong::Says(1, "error: failed retrieving file\n"), Why::Download),
        ("ready", "pacman -Q", Wrong::Says(1, "error: no database\n"), Why::Install),
        ("ready", "START", computer(), Why::Computer),
        ("ready", DOWNLOAD, computer(), Why::Computer),
        ("try-1", "START", gone(), Why::Computer),
        ("try-1", UPDATE, computer(), Why::Computer),
        ("try-1", "RESTART", computer(), Why::Computer),
    ] {
        let (r, said) = check(&mut Fake::with(disk, script, wrong));
        assert_eq!(r.outcome, Outcome::NotChecked(why), "{disk} {said}");
    }
}

#[test]
fn a_new_install_when_there_is_no_disk_or_it_is_asked_for() {
    let mut g = Fake::default();
    assert_eq!(checked(&mut g, "kept", true, None).0.outcome, Outcome::Passed);
    assert_eq!(g.did[..2], ["install new", "fork new ready"], "the kept disk stays until the check has passed");
    let mut g = Fake::with("", "INSTALL", gone());
    assert_eq!(checked(&mut g, "kept", true, None).0.outcome, Outcome::NotChecked(Why::Install));
    assert_eq!(g.did, ["install new"]);
    let (r, said) = checked(&mut Fake::default(), "none", false, None);
    assert_eq!(r.outcome, Outcome::NotChecked(Why::Install), "{said}");
    assert!(r.packages.is_empty());
}

#[test]
fn a_trial_with_a_package_of_ones_own_keeps_no_disk() {
    let mut g = Fake::default();
    let (r, _) = checked(&mut g, "kept", false, Some("echo extra".into()));
    assert_eq!(r.outcome, Outcome::Passed);
    assert!(g.did.iter().all(|d| !d.starts_with("keep")), "{:?}", g.did);
    let mut g = Fake::with("try", "echo extra", Wrong::Says(1, "error: conflicting files\n"));
    assert_eq!(checked(&mut g, "kept", false, Some("echo extra".into())).0.outcome, Outcome::Failed(Step::Update));
}
