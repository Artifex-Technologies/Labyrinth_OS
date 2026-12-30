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
    no_layer: bool,
    /// The very first answer is a failure.
    hiccup: bool,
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
        d.image.file_name().unwrap().to_string_lossy().split('.').next().unwrap().into()
    }
    /// A disk of today, or as far as the room goes.
    fn write(to: &Disk, room: bool) -> Result<(), Trouble> {
        std::fs::write(&to.vars, "today").unwrap();
        std::fs::write(&to.image, if room { "today" } else { "to" }).unwrap();
        room.then_some(()).ok_or(Trouble::Computer("no room".into()))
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
        Self::write(to, !self.no_whole)
    }
    fn layer(&mut self, from: &Disk, base: &Disk, to: &Disk) -> Result<(), Trouble> {
        self.did.push(format!("layer {} on {}: {}", Self::name(from), Self::name(base), Self::name(to)));
        Self::write(to, !self.no_layer)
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
        if std::mem::take(&mut self.hiccup) {
            return Ok(Said { code: 1, text: "a slow moment".into() });
        }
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

/// A check with a base and yesterday's layer on it; `last_good` is what was installed before.
fn check(guest: &mut Fake) -> (Report, String) {
    checked(guest, [Some("5"), Some("5")], false, None)
}

/// `ids`: of the base and of the layer that are there. In what was said is also what is there afterwards: `base 5 x` is the one that was
/// there, `base 7 today` a new one.
fn checked(guest: &mut Fake, ids: [Option<&str>; 2], anew: bool, extra: Option<String>) -> (Report, String) {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let work = std::env::temp_dir().join(format!("daily-day-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&work).unwrap();
    let [base, kept] = ["base", "kept"].map(|n| Disk::named(&work, n));
    for (d, there) in [&base, &kept].into_iter().zip(ids) {
        let Some(there) = there else { continue };
        for f in [&d.image, &d.vars] {
            std::fs::write(f, "x").unwrap();
        }
        std::fs::write(id_file(d), there).unwrap();
    }
    let files = Files { work: work.clone(), base, kept, image: anew.then(|| "x.iso".into()) };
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
    for d in [&files.base, &files.kept] {
        let left = |f: &Path| std::fs::read_to_string(f).unwrap_or("none".into());
        assert_eq!(left(&d.image), left(&d.vars));
        said += &format!("{} {} {}\n", Fake::name(d), left(&id_file(d)), left(&d.image));
    }
    let next = |e: std::io::Result<std::fs::DirEntry>| e.unwrap().file_name().to_string_lossy().contains("next");
    assert!(!std::fs::read_dir(&work).unwrap().any(next), "nothing half written is left");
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
    assert_eq!(g.did, ["fork kept ready", "fork ready try-1", "fork try-1 older-1", "layer try-1 on base: kept"]);
    assert!(r.from == Source::Kept && said.contains("base 5 x\nkept 5 today"), "{said}");
}

#[test]
fn a_disk_that_cannot_be_kept_does_not_make_the_updates_bad() {
    let (r, said) = check(&mut Fake { no_layer: true, ..Fake::default() });
    assert_eq!(r.outcome, Outcome::Passed);
    assert!(said.contains("not kept"), "{said}");
}

/// One look that fails before the updates is no reason to give up a good disk: it is started afresh, once.
#[test]
fn the_disk_before_the_updates_gets_a_second_look() {
    let mut g = Fake { hiccup: true, ..Fake::default() };
    let (r, said) = check(&mut g);
    assert!(r.outcome == Outcome::Passed && said.contains("once more, because: a slow moment"), "{said}");
    assert_eq!(g.did[..3], ["fork kept ready", "fork kept ready", "fork ready try-1"]);
    let mut g = Fake::with("ready", "START", gone());
    assert_eq!(check(&mut g).0.outcome, Outcome::NotChecked(Why::Install));
    assert_eq!(g.did, ["fork kept ready", "fork kept ready"]);
    // nothing is gained by a second look on a computer that cannot do it
    let mut g = Fake::with("ready", "START", Wrong::Trouble(Trouble::Computer("no KVM".into())));
    assert_eq!(check(&mut g).0.outcome, Outcome::NotChecked(Why::Computer));
    assert_eq!(g.did, ["fork kept ready"]);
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
        assert!(g.did.iter().all(|d| !d.starts_with("layer")), "{:?}", g.did);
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
    assert!(g.did.iter().all(|d| !d.starts_with("layer")));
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
fn a_new_install_when_there_is_no_base_or_it_is_asked_for() {
    for ids in [[Some("5"), Some("5")], [None, Some("5")], [None, None]] {
        let mut g = Fake::default();
        let (r, said) = checked(&mut g, ids, true, None);
        assert_eq!((r.outcome, r.from), (Outcome::Passed, Source::NewImage));
        assert_eq!(g.did[..2], ["install new", "fork new ready"], "the base stays until the check has passed");
        assert_eq!(g.did[4..], ["keep new base", "layer try-1 on base: kept"], "as it was before the updates");
        assert!(said.contains("base 7 today\nkept 7 today"), "{said}");
    }
    let mut g = Fake::with("", "INSTALL", gone());
    let (r, said) = checked(&mut g, [Some("5"), Some("5")], true, None);
    assert_eq!(r.outcome, Outcome::NotChecked(Why::Install));
    assert_eq!(g.did, ["install new"]);
    assert!(said.contains("base 5 x\nkept 5 x"), "{said}");
    let (r, said) = checked(&mut Fake::default(), [None, Some("5")], false, None);
    assert_eq!((r.outcome, r.from), (Outcome::NotChecked(Why::Install), Source::NewImage), "{said}");
    assert!(r.packages.is_empty());
}

/// A new install that fails leaves everything as it was: the old base and its layer go on.
#[test]
fn a_new_install_that_fails_takes_no_place() {
    let mut g = Fake::with("try", WINDOW, Wrong::Says(1, ""));
    let (r, said) = checked(&mut g, [Some("5"), Some("5")], true, None);
    assert_eq!(r.outcome, Outcome::Failed(Step::Window));
    assert!(said.contains("base 5 x\nkept 5 x"), "{said}");
    assert!(g.did.iter().all(|d| !d.starts_with("keep") && !d.starts_with("layer")), "{:?}", g.did);
}

#[test]
fn without_a_layer_of_its_own_the_base_takes_all_updates() {
    for kept in [None, Some("4")] {
        let mut g = Fake::default();
        let (r, said) = checked(&mut g, [Some("5"), kept], false, None);
        assert_eq!((r.outcome, r.from), (Outcome::Passed, Source::Kept));
        assert_eq!(g.did[0], "fork base ready", "a layer on another base is not touched");
        assert!(said.contains("base 5 x\nkept 5 today"), "{said}");
    }
}

/// No room for a new one: tomorrow goes on from what was there.
#[test]
fn a_disk_that_cannot_be_written_leaves_the_old_one() {
    let (_, said) = check(&mut Fake { no_layer: true, ..Fake::default() });
    assert!(said.contains("base 5 x\nkept 5 x"), "{said}");
    let both = [Some("5"), Some("5")];
    let (r, said) = checked(&mut Fake { no_whole: true, ..Fake::default() }, both, true, None);
    assert!(r.outcome == Outcome::Passed && said.contains("base 5 x\nkept 5 x"), "{said}");
    // the old layer is of another base now, which its id says
    let (_, said) = checked(&mut Fake { no_layer: true, ..Fake::default() }, both, true, None);
    assert!(said.contains("base 7 today\nkept 5 x"), "{said}");
}

/// Between the first file and the last there is no id: a computer that is switched off there has no disk, and not half of two.
#[test]
fn a_disk_has_no_id_while_it_takes_its_place() {
    let work = std::env::temp_dir().join(format!("daily-place-{}", std::process::id()));
    let disk = Disk::named(&work, "kept");
    // (a folder where the disk belongs: the last step but one fails)
    std::fs::create_dir_all(&disk.image).unwrap();
    std::fs::write(id_file(&disk), "5").unwrap();
    assert!(replace(&disk, "5", |next| Fake::write(next, true)).is_err());
    assert!(std::fs::read_to_string(&disk.vars).unwrap() == "today" && !id_file(&disk).exists());
    std::fs::remove_dir_all(&work).unwrap();
}

#[test]
fn a_trial_with_a_package_of_ones_own_keeps_no_disk() {
    let mut g = Fake::default();
    let (r, _) = checked(&mut g, [Some("5"), Some("5")], false, Some("echo extra".into()));
    assert_eq!(r.outcome, Outcome::Passed);
    assert!(g.did.iter().all(|d| !d.starts_with("layer")), "{:?}", g.did);
    let mut g = Fake::with("try", "echo extra", Wrong::Says(1, "error: conflicting files\n"));
    assert_eq!(checked(&mut g, [Some("5"), Some("5")], false, Some("echo extra".into())).0.outcome, Outcome::Failed(Step::Update));
}
