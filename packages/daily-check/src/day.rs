//! One day's check. The install (the kept disk, or a new one from the image) starts and is looked at before anything is updated;
//! then the updates are downloaded. From that disk the update is tried: installed without a mirror, restarted, looked at again, and
//! the version from before it started. A failure counts when a second try from the same disk fails at the same step.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::disk::PASSWORD;
use crate::guest::{Disk, Guest, Trouble};
use crate::result::{differing, installed, Outcome, Report, Step, Why};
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
    /// Yesterday's disk, where a check that passed also leaves today's.
    pub kept: Disk,
    /// The released image, for a new install.
    pub image: Option<PathBuf>,
}

pub struct Day<'a, G: Guest> {
    pub guest: &'a mut G,
    pub files: &'a Files,
    /// The packages of the last check that passed.
    pub last_good: BTreeMap<String, String>,
    /// For trying the check itself: packages that go in after the day's updates (a script for the guest). Its disk is never kept.
    pub extra: Option<String>,
    /// Install from the image although there is a kept disk.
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
    health: Health,
    /// Whether anything waits: without an update there is no version from before it.
    updates: bool,
    /// What is installed once the updates are.
    expected: BTreeMap<String, String>,
}

impl<G: Guest> Day<'_, G> {
    pub fn check(&mut self, now: u64) -> Report {
        let (outcome, packages) = match self.prepare() {
            Err((why, said)) => {
                (self.say)(&format!("not checked: {}: {said}", why.word()));
                (Outcome::NotChecked(why), BTreeMap::new())
            }
            Ok(ready) => self.twice(&ready),
        };
        let new = differing(&packages, &self.last_good);
        Report { checked: now, outcome, packages, new }
    }

    fn twice(&mut self, ready: &Ready) -> (Outcome, BTreeMap<String, String>) {
        let mut packages = ready.expected.clone();
        let mut first = None;
        for n in 1..=2 {
            (self.say)(&format!("try {n}: the update"));
            let end = self.attempt(ready, n, &mut packages);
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
    fn prepare(&mut self) -> Result<Ready, (Why, String)> {
        let of = |t: Trouble, guest: Why| match t {
            Trouble::Computer(s) => (Why::Computer, s),
            Trouble::Guest(s) => (guest, s),
        };
        let mut from = self.files.kept.clone();
        if self.anew || !from.image.is_file() || !from.vars.is_file() {
            let image = self.files.image.clone().ok_or((Why::Install, "no kept disk, and no image to install".into()))?;
            (self.say)("a new install from the image");
            // (not onto the kept disk: that one stays until a check has passed)
            from = Disk::named(&self.files.work, "new");
            self.guest.install(&image, &from).map_err(|t| of(t, Why::Install))?;
        }
        let disk = Disk::named(&self.files.work, "ready");
        self.guest.fork(&from, &disk).map_err(|t| of(t, Why::Install))?;
        (self.say)("the system before the updates");
        // (a start that failed may have left the VM running: it is stopped below all the same)
        let looked = self.guest.start(&disk).map_err(Stop::from).and_then(|()| self.look("before", None));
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
        Ok(Ready { disk, health, updates, expected })
    }

    fn attempt(&mut self, ready: &Ready, n: u32, packages: &mut BTreeMap<String, String>) -> Result<(), Stop> {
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
            if let Err(t) = self.guest.whole(&disk, &self.files.kept) {
                (self.say)(&format!("the disk was not kept: {t:?}"));
            }
        }
        Ok(())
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
