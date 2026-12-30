//! The VM of the tests: made up, and wrong where a test wants it.

use std::path::Path;
use std::time::Duration;

use crate::day::{PENDING, UPDATE};
use crate::guest::{Disk, Guest, Trouble};
use crate::look::{HEALTH, STARTED};
use crate::shell::Said;

/// A VM that answers each script as it should, but for the changes: (disk, a word of the script, answer).
#[derive(Default)]
pub struct Fake {
    pub wrong: Vec<(&'static str, &'static str, Wrong)>,
    /// The disk it runs from, and whether the update is on it.
    pub on: Option<String>,
    pub updated: bool,
    /// Whether it started again since then.
    pub again: bool,
    pub did: Vec<String>,
    pub typed: Vec<String>,
    /// The pictures' names.
    pub seen: Vec<String>,
    pub dark: Vec<&'static str>,
    pub silent: Vec<&'static str>,
    pub offline: bool,
    /// Nothing waits.
    pub current: bool,
    pub no_whole: bool,
    pub no_layer: bool,
    /// The very first answer is a failure.
    pub hiccup: bool,
}

#[derive(Clone)]
pub enum Wrong {
    Says(i32, &'static str),
    Trouble(Trouble),
}

pub const BEFORE: &str = "greetd 1-1\nmesa 3-1\nzlib 1-1\n";
pub const AFTER: &str = "greetd 2-1\nmesa 3-1\nzlib 1-1\n";

impl Fake {
    pub fn with(disk: &'static str, script: &'static str, wrong: Wrong) -> Fake {
        Fake { wrong: vec![(disk, script, wrong)], ..Fake::default() }
    }
    pub fn and(mut self, disk: &'static str, script: &'static str, wrong: Wrong) -> Fake {
        self.wrong.push((disk, script, wrong));
        self
    }
    pub fn name(d: &Disk) -> String {
        d.image.file_name().unwrap().to_string_lossy().split('.').next().unwrap().into()
    }
    /// A disk of today, or as far as the room goes.
    pub fn write(to: &Disk, room: bool) -> Result<(), Trouble> {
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
        self.typed.push(text.into());
        Ok(())
    }
    fn screen(&mut self, name: &str, _limit: Duration) -> Result<bool, Trouble> {
        self.seen.push(name.into());
        Ok(!self.dark.contains(&name))
    }
    fn screen_beside(&mut self, name: &str, other: &str, _same: bool, limit: Duration) -> Result<bool, Trouble> {
        assert!(self.seen.contains(&other.to_string()), "{other} was looked at before");
        self.screen(name, limit)
    }
    fn online(&mut self) -> bool {
        !self.offline
    }
    fn heard_the_tone(&mut self) -> bool {
        !self.silent.iter().any(|d| self.on.as_deref() == Some(d))
    }
}

pub fn gone() -> Wrong {
    Wrong::Trouble(Trouble::Guest("no answer".into()))
}
