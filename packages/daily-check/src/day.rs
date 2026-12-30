//! One day's check. The install (yesterday's disk, or a new one from an image) starts and is looked at before anything is updated;
//! then the updates are downloaded. From that disk the update is tried: installed without a mirror, restarted, looked at again, and
//! the version from before it started. A failure counts when a second try from the same disk fails at the same step.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::disk::PASSWORD;
use crate::guest::{Disk, Guest, Trouble};
use crate::result::{differing, installed, Outcome, Report, Source, Step, Why};
use crate::{shell, sound};

const STARTED: &str = include_str!("guest/started.sh");
const DESKTOP: &str = include_str!("guest/desktop.sh");
const WINDOW: &str = include_str!("guest/window.sh");
const HEALTH: &str = include_str!("guest/health.sh");
pub const NETWORK: &str = include_str!("guest/network.sh");
const DOWNLOAD: &str = include_str!("guest/download.sh");
const PENDING: &str = include_str!("guest/pending.sh");
const UPDATE: &str = include_str!("guest/update.sh");
const OLDER: &str = include_str!("guest/older.sh");
const TIDY: &str = include_str!("guest/tidy.sh");
pub const SCRIPTS: [&str; 10] = [STARTED, DESKTOP, WINDOW, HEALTH, NETWORK, DOWNLOAD, PENDING, UPDATE, OLDER, TIDY];

const fn minutes(n: u64) -> Duration {
    Duration::from_secs(n * 60)
}

/// The files of a check.
pub struct Files {
    /// The disks that are made on the way.
    pub work: PathBuf,
    /// An install as it was new. It is never written to: only another new one takes its place.
    pub base: Disk,
    /// Yesterday's disk, a layer on the base, where a check that passed also leaves today's.
    pub kept: Disk,
    /// The image for a new install.
    pub image: Option<PathBuf>,
}

/// A base and its layers have the same id: a layer on any other disk would be rubble.
fn id(of: &Disk) -> Option<String> {
    let there = of.image.is_file() && of.vars.is_file();
    std::fs::read_to_string(id_file(of)).ok().filter(|id| there && !id.is_empty())
}

/// The id of the base that is there and is to be taken, and which install the check is of.
fn begins(files: &Files, anew: bool) -> (Option<String>, Source) {
    let base = id(&files.base).filter(|_| !anew);
    let from = if base.is_some() { Source::Kept } else { Source::NewImage };
    (base, from)
}

/// A check that the computer could not even begin.
pub fn not_begun(files: &Files, anew: bool, now: u64) -> Report {
    let outcome = Outcome::NotChecked(Why::Computer);
    Report { checked: now, from: begins(files, anew).1, outcome, packages: BTreeMap::new(), new: BTreeSet::new() }
}

fn id_file(of: &Disk) -> PathBuf {
    of.image.with_extension("id")
}

/// `make` writes a disk that takes the place of `disk`. One that could not be made (no room) leaves the old one as it was, and at no
/// moment does an id stand beside files that do not belong together.
fn replace(disk: &Disk, id: &str, make: impl FnOnce(&Disk) -> Result<(), Trouble>) -> Result<(), Trouble> {
    let (next, file) =
        (Disk { image: disk.image.with_extension("next.qcow2"), vars: disk.vars.with_extension("next.vars") }, id_file(disk));
    let place = || {
        // (qemu-img leaves what it wrote in memory: after a power cut the id could be there and the disk not)
        for f in [&next.image, &next.vars] {
            std::fs::File::open(f)?.sync_all()?;
        }
        if file.exists() {
            std::fs::remove_file(&file)?;
        }
        std::fs::rename(&next.vars, &disk.vars)?;
        std::fs::rename(&next.image, &disk.image)?;
        std::fs::write(&file, id)
    };
    let done = make(&next).and_then(|()| place().map_err(|e: std::io::Error| Trouble::Computer(format!("{}: {e}", disk.image.display()))));
    let _ = std::fs::remove_file(&next.image);
    let _ = std::fs::remove_file(&next.vars);
    done
}

pub struct Day<'a, G: Guest> {
    pub guest: &'a mut G,
    pub files: &'a Files,
    /// The packages of the last check that passed.
    pub last_good: BTreeMap<String, String>,
    /// For trying the check itself: packages that go in after the day's updates (a script for the guest). Its disk is never kept.
    pub extra: Option<String>,
    /// Install from the image although there is a base.
    pub anew: bool,
    pub say: &'a mut dyn FnMut(&str),
}

/// What a look at the running desktop found: the services that failed and the self check's faults.
type Health = BTreeSet<String>;

/// Why a look or a try ended early.
#[derive(Clone, Debug, PartialEq)]
enum Stop {
    At(Step, String),
    Trouble(Trouble),
}

impl From<Trouble> for Stop {
    fn from(t: Trouble) -> Stop {
        Stop::Trouble(t)
    }
}

struct Ready {
    disk: Disk,
    /// The install it began with, when that is a new one.
    new: Option<Disk>,
    health: Health,
    /// Whether anything waits: without an update there is no version from before it.
    updates: bool,
    /// What is installed once the updates are.
    expected: BTreeMap<String, String>,
}

impl<G: Guest> Day<'_, G> {
    pub fn check(&mut self, now: u64) -> Report {
        let (base, from) = begins(self.files, self.anew);
        let (outcome, packages) = match self.prepare(base.as_deref()) {
            Err((why, said)) => {
                (self.say)(&format!("not checked: {}: {said}", why.word()));
                (Outcome::NotChecked(why), BTreeMap::new())
            }
            Ok(ready) => self.twice(&ready, &base.unwrap_or_else(|| now.to_string())),
        };
        let new = differing(&packages, &self.last_good);
        Report { checked: now, from, outcome, packages, new }
    }

    fn twice(&mut self, ready: &Ready, base: &str) -> (Outcome, BTreeMap<String, String>) {
        let mut packages = ready.expected.clone();
        let mut first = None;
        for n in 1..=2 {
            (self.say)(&format!("try {n}: the update"));
            let end = self.attempt(ready, n, base, &mut packages);
            // (whatever happened, the next one starts with no VM running)
            let stopped = self.guest.stop();
            let step = match end.and_then(|()| stopped.map_err(Stop::from)) {
                Ok(()) => {
                    // a try that passed after one that failed is no good sign, and no disk to go on from
                    return (if n == 1 { Outcome::Passed } else { Outcome::NotChecked(Why::Unsteady) }, packages);
                }
                Err(Stop::At(step, said)) => {
                    (self.say)(&format!("try {n} failed at {}: {said}", step.word()));
                    step
                }
                Err(Stop::Trouble(t)) => {
                    (self.say)(&format!("try {n}: {t:?}"));
                    return (Outcome::NotChecked(Why::Computer), packages);
                }
            };
            match first {
                None => first = Some(step),
                Some(before) if before == step => return (Outcome::Failed(step), packages),
                Some(_) => return (Outcome::NotChecked(Why::Unsteady), packages),
            }
        }
        unreachable!("the second try returns")
    }

    /// The install as it is before the updates, seen to be in order, with the updates downloaded.
    fn prepare(&mut self, base: Option<&str>) -> Result<Ready, (Why, String)> {
        let of = |t: Trouble, guest: Why| match t {
            Trouble::Computer(s) => (Why::Computer, s),
            Trouble::Guest(s) => (guest, s),
        };
        let mut new = None;
        let from = if base.is_none() {
            let image = self.files.image.clone().ok_or((Why::Install, "no install that was kept, and no image for a new one".into()))?;
            (self.say)("a new install from the image");
            // (not in the place of the base: that one stays until a check has passed)
            let disk = Disk::named(&self.files.work, "new");
            self.guest.install(&image, &disk).map_err(|t| of(t, Why::Install))?;
            new.insert(disk).clone()
        } else if id(&self.files.kept).as_deref() == base {
            (self.say)("the disk of the last check that passed");
            self.files.kept.clone()
        } else {
            (self.say)("the base, with nothing on it");
            self.files.base.clone()
        };
        let disk = Disk::named(&self.files.work, "ready");
        (self.say)("the system before the updates");
        let mut looked = self.before(&from, &disk, 1);
        // (one slow moment is no reason to give up a good disk: the updates have two tries as well)
        if let Err(Stop::At(_, said) | Stop::Trouble(Trouble::Guest(said))) = &looked {
            (self.say)(&format!("once more, because: {said}"));
            let _ = self.guest.stop();
            looked = self.before(&from, &disk, 2);
        }
        // (a start that failed may have left the VM running: it is stopped below all the same)
        let health = looked.map_err(|s| match s {
            Stop::At(step, said) => (Why::Install, format!("before the updates, at {}: {said}", step.word())),
            Stop::Trouble(t) => of(t, Why::Install),
        });
        let rest = health.and_then(|health| {
            (self.say)("the download");
            let said = self.guest.ask(DOWNLOAD, minutes(60)).map_err(|t| of(t, Why::Download))?;
            if said.code != 0 {
                return Err((Why::Download, said.text));
            }
            let mut list = |script: &str| self.guest.ask(script, minutes(3)).map_err(|t| of(t, Why::Install)).map(|s| s.text);
            let (have, pending) = (list("pacman -Q")?, list(PENDING)?);
            let mut expected = installed(&have).map_err(|e| (Why::Install, e))?;
            if !pending.is_empty() {
                expected.extend(installed(&pending).map_err(|e| (Why::Install, e))?);
            }
            Ok((health, !pending.is_empty(), expected))
        });
        let stopped = self.guest.stop();
        let (health, updates, expected) = rest?;
        stopped.map_err(|t| of(t, Why::Install))?;
        Ok(Ready { disk, new, health, updates, expected })
    }

    /// `disk` begins as `from` is, and is looked at.
    fn before(&mut self, from: &Disk, disk: &Disk, n: u32) -> Result<Health, Stop> {
        self.guest.fork(from, disk)?;
        self.guest.start(disk)?;
        self.look(&format!("before-{n}"), None)
    }

    fn attempt(&mut self, ready: &Ready, n: u32, base: &str, packages: &mut BTreeMap<String, String>) -> Result<(), Stop> {
        let disk = Disk::named(&self.files.work, &format!("try-{n}"));
        self.guest.fork(&ready.disk, &disk)?;
        // it started a moment ago: when it does not now, it is not the updates
        self.guest.start(&disk).map_err(|t| Stop::Trouble(Trouble::Computer(format!("the start before the update: {t:?}"))))?;
        let at = |step: Step| move |t: Trouble| step_or_computer(step, t);
        let mut scripts = vec![UPDATE.to_string()];
        scripts.extend(self.extra.clone());
        for script in scripts {
            let said = self.guest.ask(&script, minutes(60)).map_err(at(Step::Update))?;
            if said.code != 0 {
                return Err(Stop::At(Step::Update, last_lines(&said.text)));
            }
        }
        let said = self.guest.ask("pacman -Q", minutes(3)).map_err(at(Step::Update))?;
        *packages = installed(&said.text).map_err(|e| Stop::At(Step::Update, e))?;
        (self.say)(&format!("try {n}: the restart"));
        self.guest.restart().map_err(at(Step::Restart))?;
        self.look(&format!("try-{n}"), Some(&ready.health))?;
        if n == 1 && self.extra.is_none() {
            self.guest.ask(TIDY, minutes(5)).map_err(at(Step::Restart))?;
        }
        self.guest.stop().map_err(at(Step::Restart))?;
        if ready.updates || self.extra.is_some() {
            (self.say)(&format!("try {n}: the version from before the update"));
            self.older(&disk, n)?;
        }
        if n == 1 && self.extra.is_none() {
            // the updates are good all the same: tomorrow then goes on from yesterday's disk
            if let Err(t) = self.keep(&disk, ready.new.as_ref(), base) {
                (self.say)(&format!("the disk was not kept: {t:?}"));
            }
        }
        Ok(())
    }

    /// `disk` is what the next check goes on from. An install that was new today becomes the base, as it was before the updates.
    fn keep(&mut self, disk: &Disk, new: Option<&Disk>, base: &str) -> Result<(), Trouble> {
        let Files { base: below, kept, .. } = self.files;
        if let Some(new) = new {
            replace(below, base, |next| self.guest.whole(new, next))?;
        }
        replace(kept, base, |next| self.guest.layer(disk, below, next))
    }

    /// The desktop as somebody would find it. `before`: what was already wrong before the updates (None: tell it).
    fn look(&mut self, name: &str, before: Option<&Health>) -> Result<Health, Stop> {
        let at = |step: Step| move |t: Trouble| step_or_computer(step, t);
        self.itself()?;
        if !self.guest.screen(&format!("{name}-login"), minutes(1)).map_err(at(Step::LoginScreen))? {
            return Err(Stop::At(Step::LoginScreen, "the screen shows nothing".into()));
        }
        self.guest.type_text(&format!("{PASSWORD}\n")).map_err(at(Step::Desktop))?;
        self.must(Step::Desktop, DESKTOP, 4)?;
        if !self.guest.screen(&format!("{name}-desktop"), minutes(1)).map_err(at(Step::Desktop))? {
            return Err(Stop::At(Step::Desktop, "the screen shows nothing".into()));
        }
        self.must(Step::Window, WINDOW, 2)?;
        if let Err(stop) = self.must(Step::Network, NETWORK, 2) {
            let ours = matches!(stop, Stop::At(..)) && !self.guest.online();
            return Err(if ours { Stop::Trouble(Trouble::Computer("this computer is not online itself".into())) } else { stop });
        }
        let tone = format!("TONE={}\n{}", shell::encode(&sound::tone()), include_str!("guest/sound.sh"));
        self.must(Step::Sound, &tone, 2)?;
        if !self.guest.heard_the_tone() {
            return Err(Stop::At(Step::Sound, "the sound card did not get the tone".into()));
        }
        let health: Health = self.guest.ask(HEALTH, minutes(3)).map_err(at(Step::Services))?.text.lines().map(str::to_string).collect();
        if let Some(before) = before {
            let more: Vec<&str> = health.difference(before).map(String::as_str).collect();
            if !more.is_empty() {
                let step = if more.iter().any(|l| l.starts_with("service ")) { Step::Services } else { Step::SelfCheck };
                return Err(Stop::At(step, more.join(", ")));
            }
        }
        Ok(health)
    }

    /// On a copy, so that the disk that is kept never hears of it: the older version is picked for one start.
    fn older(&mut self, disk: &Disk, n: u32) -> Result<(), Stop> {
        let at = |step: Step| move |t: Trouble| step_or_computer(step, t);
        let copy = Disk::named(&self.files.work, &format!("older-{n}"));
        self.guest.fork(disk, &copy)?;
        // (this is also the second start of the updated system)
        self.guest.start(&copy).map_err(at(Step::Restart))?;
        self.itself()?;
        self.must(Step::OlderVersion, OLDER, 1)?;
        self.guest.restart().map_err(at(Step::OlderVersion))?;
        let said = self.must(Step::OlderVersion, STARTED, 4)?;
        if !said.contains("an older version runs") {
            return Err(Stop::At(Step::OlderVersion, "the system itself started instead".into()));
        }
        if !self.guest.screen(&format!("try-{n}-older"), minutes(1)).map_err(at(Step::OlderVersion))? {
            return Err(Stop::At(Step::OlderVersion, "the screen shows nothing".into()));
        }
        self.guest.stop().map_err(at(Step::OlderVersion))
    }

    /// The login screen is there, and it is the system's own, on its usual kernel: when that does not start, the boot menu can go on with
    /// an older version or the other kernel, and all looks well.
    fn itself(&mut self) -> Result<(), Stop> {
        let said = self.must(Step::LoginScreen, STARTED, 4)?;
        if said.contains("the system itself runs") && said.contains("on its usual kernel") {
            return Ok(());
        }
        Err(Stop::At(Step::Restart, format!("something else started: {}", last_lines(&said))))
    }

    fn must(&mut self, step: Step, script: &str, limit: u64) -> Result<String, Stop> {
        let said = self.guest.ask(script, minutes(limit)).map_err(|t| step_or_computer(step, t))?;
        if said.code == 0 {
            Ok(said.text)
        } else {
            Err(Stop::At(step, last_lines(&said.text)))
        }
    }
}

fn step_or_computer(step: Step, t: Trouble) -> Stop {
    match t {
        Trouble::Guest(said) => Stop::At(step, said),
        t => Stop::Trouble(t),
    }
}

fn last_lines(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(15)..].join("\n")
}

/// The disks a check makes on its way are gone after it; the pictures and the console's files stay.
pub fn clear(work: &Path) {
    for name in ["new", "ready", "try-1", "try-2", "older-1", "older-2"] {
        let d = Disk::named(work, name);
        let _ = std::fs::remove_file(d.image);
        let _ = std::fs::remove_file(d.vars);
    }
}

#[cfg(test)]
#[path = "day_tests.rs"]
mod tests;
