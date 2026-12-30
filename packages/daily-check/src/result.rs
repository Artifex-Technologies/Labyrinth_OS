//! The result, `daily-check.json`, format 1. The job with the VM writes it; a second job, which alone may upload, reads it as
//! untrusted data and writes it anew from what it understood. Agora has a sentence for each word: no text from the VM reaches a person.

use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};

use crate::R;

/// More than an ordinary install has packages, less than a file that is not a result.
const MOST_PACKAGES: usize = 5000;
pub const MOST_BYTES: usize = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Passed,
    /// The updates did it: twice, at this step.
    Failed(Step),
    /// Nothing is known today, for this reason.
    NotChecked(Why),
}

macro_rules! words {
    ($(#[$doc:meta])* $name:ident { $($(#[$d:meta])* $item:ident = $word:literal,)+ }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum $name { $($(#[$d])* $item,)+ }
        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$item,)+];
            pub fn word(self) -> &'static str {
                match self { $($name::$item => $word,)+ }
            }
            fn of(word: &str) -> Option<$name> {
                Self::ALL.iter().copied().find(|s| s.word() == word)
            }
        }
    };
}

words! {
    /// What can fail, in the order it is looked at.
    Step {
        /// pacman refused the updates, or a hook of theirs failed.
        Update = "update",
        /// The system did not come up after the restart.
        Restart = "restart",
        /// No login screen.
        LoginScreen = "login-screen",
        /// A service failed that ran before.
        Services = "services",
        /// labyrinth-selfcheck finds a fault that was not there before.
        SelfCheck = "self-check",
        /// Signing in does not bring the desktop up.
        Desktop = "desktop",
        /// A window does not open.
        Window = "window",
        /// The lock screen does not come, opens for a wrong password, or does not open for the right one.
        LockScreen = "lock-screen",
        Network = "network",
        Sound = "sound",
        /// The version from before the updates does not start.
        OlderVersion = "older-version",
    }
}

words! {
    /// Why nothing is known.
    Why {
        /// The computer it runs on cannot run the VM (no KVM, a processor that is too old, no room).
        Computer = "computer",
        /// No install to start from, or the one there did not come up before any update.
        Install = "install",
        /// The updates could not be downloaded.
        Download = "download",
        /// The two attempts did not end the same way.
        Unsteady = "unsteady",
    }
}

words! {
    /// The install that was checked.
    Source {
        /// One that was there before today and takes the updates as they come.
        Kept = "kept",
        /// One made today, from an image. An image built today brings most of the day's packages along: then little was updated.
        NewImage = "new-image",
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    /// Seconds since 1970, UTC.
    pub checked: u64,
    pub from: Source,
    pub outcome: Outcome,
    /// Every installed package after the updates, with its version.
    pub packages: BTreeMap<String, String>,
    /// Those that differ from the last check that passed.
    pub new: BTreeSet<String>,
}

/// The packages of `now` that are not in `before` in the same version.
pub fn differing(now: &BTreeMap<String, String>, before: &BTreeMap<String, String>) -> BTreeSet<String> {
    now.iter().filter(|(name, version)| before.get(*name) != Some(version)).map(|(name, _)| name.clone()).collect()
}

/// `pacman -Q`'s lines. One that is not "name version" is a fault, not something to leave out.
pub fn installed(said: &str) -> R<BTreeMap<String, String>> {
    let mut all = BTreeMap::new();
    for line in said.lines() {
        match line.split_once(' ') {
            Some((name, version)) if a_name(name) && a_version(version) => all.insert(name.into(), version.into()),
            _ => return Err(format!("not a line of pacman -Q: {line:?}")),
        };
    }
    match all.len() {
        0 => Err("pacman -Q listed nothing".into()),
        n if n > MOST_PACKAGES => Err(format!("{n} packages are more than an install has")),
        _ => Ok(all),
    }
}

/// pacman's rule for a name.
fn a_name(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && !s.starts_with(['-', '.'])
        && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_uppercase() || b.is_ascii_digit() || b"@._+-".contains(&b))
}

/// [epoch:]version-release
fn a_version(s: &str) -> bool {
    (1..=128).contains(&s.len()) && s.contains('-') && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._+-:~^".contains(&b))
}

impl Report {
    pub fn to_json(&self) -> String {
        let (result, step) = match self.outcome {
            Outcome::Passed => ("passed", None),
            Outcome::Failed(s) => ("failed", Some(s.word())),
            Outcome::NotChecked(w) => ("not-checked", Some(w.word())),
        };
        let mut o = Map::new();
        o.insert("format".into(), json!(1));
        o.insert("checked".into(), json!(utc(self.checked)));
        o.insert("from".into(), json!(self.from.word()));
        o.insert("result".into(), json!(result));
        if let Some(step) = step {
            o.insert("step".into(), json!(step));
        }
        o.insert("packages".into(), json!(self.packages));
        o.insert("new".into(), json!(self.new));
        format!("{:#}\n", Value::Object(o))
    }

    /// Reads a result strictly: every field as this program writes it, nothing else in it.
    pub fn from_json(text: &str) -> R<Report> {
        if text.len() > MOST_BYTES {
            return Err("the result is too large".into());
        }
        let v: Value = serde_json::from_str(text).map_err(|e| format!("the result is not JSON: {e}"))?;
        let o = v.as_object().ok_or("the result is not an object")?;
        if let Some(k) = o.keys().find(|k| !["format", "checked", "from", "result", "step", "packages", "new"].contains(&k.as_str())) {
            return Err(format!("the result has a field it should not have: {k:?}"));
        }
        if o.get("format") != Some(&json!(1)) {
            return Err("the result is not of format 1".into());
        }
        let word = |k: &str| o.get(k).and_then(Value::as_str);
        let outcome = match (word("result"), o.get("step"), word("step")) {
            (Some("passed"), None, _) => Outcome::Passed,
            (Some("failed"), _, Some(s)) => Outcome::Failed(Step::of(s).ok_or("an unknown step")?),
            (Some("not-checked"), _, Some(s)) => Outcome::NotChecked(Why::of(s).ok_or("an unknown reason")?),
            _ => return Err("no result in it".into()),
        };
        let checked = word("checked").and_then(from_utc).ok_or("no time in it")?;
        let from = word("from").and_then(Source::of).ok_or("not said from which install")?;
        let mut packages = BTreeMap::new();
        for (name, version) in o.get("packages").and_then(Value::as_object).ok_or("no packages in it")? {
            match version.as_str() {
                Some(version) if a_name(name) && a_version(version) => packages.insert(name.clone(), version.to_string()),
                _ => return Err(format!("not a package: {name:?}")),
            };
        }
        if packages.len() > MOST_PACKAGES {
            return Err("too many packages".into());
        }
        let mut new = BTreeSet::new();
        for name in o.get("new").and_then(Value::as_array).ok_or("no list of new packages in it")? {
            match name.as_str() {
                Some(name) if packages.contains_key(name) => new.insert(name.to_string()),
                _ => return Err(format!("new, but not installed: {name}")),
            };
        }
        if packages.is_empty() && !matches!(outcome, Outcome::NotChecked(_)) {
            return Err("a result about no package".into());
        }
        Ok(Report { checked, from, outcome, packages, new })
    }
}

/// 2026-12-30T14:40:00Z
pub fn utc(secs: u64) -> String {
    // the days since 1970 as a date (Howard Hinnant's civil_from_days, for days that are not before 1970)
    let z = secs / 86400 + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (day, month) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let year = yoe + era * 400 + u64::from(month <= 2);
    let s = secs % 86400;
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", s / 3600, s / 60 % 60, s % 60)
}

/// The seconds of a time as `utc` writes it, and of nothing else.
pub fn from_utc(t: &str) -> Option<u64> {
    let n = |r: std::ops::Range<usize>| t.get(r).filter(|s| s.bytes().all(|b| b.is_ascii_digit())).and_then(|s| s.parse::<u64>().ok());
    let (y, m, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    if y < 1970 || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y2 = if m <= 2 { y - 1 } else { y };
    let (era, yoe) = (y2 / 400, y2 % 400);
    let doy = (153 * if m > 2 { m - 3 } else { m + 9 } + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    let secs = days * 86400 + n(11..13)? * 3600 + n(14..16)? * 60 + n(17..19)?;
    (utc(secs) == t).then_some(secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(p: &[(&str, &str)]) -> BTreeMap<String, String> {
        p.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    }

    fn report(outcome: Outcome) -> Report {
        let packages = set(&[("greetd", "0.10.3-3"), ("mesa", "3:26.3.1-1"), ("zlib", "1:1.3.1-2")]);
        let new = differing(&packages, &set(&[("greetd", "0.10.3-2"), ("zlib", "1:1.3.1-2"), ("gone", "1-1")]));
        Report { checked: 1_798_641_600, from: Source::Kept, outcome, packages, new }
    }

    #[test]
    fn a_result_is_read_as_it_was_written() {
        let all = [Outcome::Passed]
            .into_iter()
            .chain(Step::ALL.iter().map(|s| Outcome::Failed(*s)))
            .chain(Why::ALL.iter().map(|w| Outcome::NotChecked(*w)));
        for outcome in all {
            let r = report(outcome);
            assert_eq!(Report::from_json(&r.to_json()).unwrap(), r);
        }
        let r = report(Outcome::Failed(Step::LoginScreen));
        assert_eq!(r.new.iter().collect::<Vec<_>>(), ["greetd", "mesa"], "a new version and a new package, not one that is gone");
        let j = r.to_json();
        assert!(j.contains("\"checked\": \"2026-12-30T14:40:00Z\"") && j.contains("\"step\": \"login-screen\""), "{j}");
        assert!(!report(Outcome::Passed).to_json().contains("step"));
        let r = Report { from: Source::NewImage, ..report(Outcome::Passed) };
        assert!(r.to_json().contains("\"from\": \"new-image\""));
        assert_eq!(Report::from_json(&r.to_json()).unwrap(), r);
    }

    #[test]
    fn a_result_that_is_not_ours_is_refused() {
        let good = report(Outcome::Failed(Step::Update)).to_json();
        for (from, to) in [
            ("\"format\": 1", "\"format\": 2"),
            ("\"format\": 1", "\"format\": 1, \"note\": \"<b>hello</b>\""),
            ("\"failed\"", "\"passed\""),
            ("\"failed\"", "\"broken\""),
            ("\"from\": \"kept\",", ""),
            ("\"kept\"", "\"the released image\""),
            ("\"update\"", "\"call this number\""),
            ("\"update\"", "\"download\""),
            ("2026-12-30T14:40:00Z", "2026-13-30T14:40:00Z"),
            ("2026-12-30T14:40:00Z", "2026-02-30T14:40:00Z"),
            ("2026-12-30T14:40:00Z", "yesterday"),
            ("0.10.3-3", "0.10.3-3 (see example.org)"),
            ("\"zlib\"", "\"z lib\""),
            ("\"zlib\"", "\"-zlib\""),
            ("\"greetd\",", "\"other\","),
            ("\"1:1.3.1-2\"", "7"),
        ] {
            assert!(good.contains(from), "{from}");
            assert!(Report::from_json(&good.replacen(from, to, 1)).is_err(), "{from} -> {to}");
        }
        assert!(Report::from_json("[]").is_err() && Report::from_json("").is_err());
        assert!(Report::from_json(&(good.clone() + &" ".repeat(MOST_BYTES))).is_err());
        let empty = Report { packages: BTreeMap::new(), new: BTreeSet::new(), ..report(Outcome::Passed) };
        assert!(Report::from_json(&empty.to_json()).is_err());
        let unknown = Report { outcome: Outcome::NotChecked(Why::Computer), ..empty };
        assert_eq!(Report::from_json(&unknown.to_json()).unwrap(), unknown, "nothing is known, of no package");
    }

    #[test]
    fn what_pacman_lists() {
        assert_eq!(installed("a 1-1\nb-git 2.0:r3.gabc-1\n").unwrap(), set(&[("a", "1-1"), ("b-git", "2.0:r3.gabc-1")]));
        assert!(installed("").is_err());
        assert!(installed("error: could not open database\n").is_err());
    }

    #[test]
    fn times() {
        for (secs, t) in [(0, "1970-01-01T00:00:00Z"), (951_782_400, "2000-02-29T00:00:00Z"), (4_107_542_399, "2100-02-28T23:59:59Z")] {
            assert_eq!(utc(secs), t);
            assert_eq!(from_utc(t), Some(secs));
        }
        assert_eq!(from_utc("2026-12-30T24:00:00Z"), None);
        assert_eq!(from_utc("2026-12-30T14:40:00"), None);
    }
}
