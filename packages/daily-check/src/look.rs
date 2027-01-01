//! The looks at a system that has just started: the login screen, the desktop, a window, the lock screen, the network, the sound, and
//! what has failed. The daily check (day.rs) and the check of a new install (new.rs) look at the same things.

use std::collections::BTreeSet;
use std::time::Duration;

use crate::disk::{PASSWORD, WRONG_PASSWORD};
use crate::guest::{Guest, Trouble};
use crate::result::Step;
use crate::{shell, sound};

pub const STARTED: &str = include_str!("guest/started.sh");
pub const DESKTOP: &str = include_str!("guest/desktop.sh");
pub const WINDOW: &str = include_str!("guest/window.sh");
pub const LOCK: &str = include_str!("guest/lock.sh");
pub const STILL_LOCKED: &str = include_str!("guest/still-locked.sh");
pub const UNLOCKED: &str = include_str!("guest/unlocked.sh");
pub const HEALTH: &str = include_str!("guest/health.sh");
pub const NETWORK: &str = include_str!("guest/network.sh");
pub const SCRIPTS: [&str; 8] = [STARTED, DESKTOP, WINDOW, LOCK, STILL_LOCKED, UNLOCKED, HEALTH, NETWORK];

pub const fn minutes(n: u64) -> Duration {
    Duration::from_secs(n * 60)
}

/// What a look at the running desktop found: the services that failed and the self check's faults.
pub type Health = BTreeSet<String>;

/// Why a look or a try ended early.
#[derive(Clone, Debug, PartialEq)]
pub enum Stop {
    At(Step, String),
    Trouble(Trouble),
}

impl From<Trouble> for Stop {
    fn from(t: Trouble) -> Stop {
        Stop::Trouble(t)
    }
}

/// The desktop as somebody would find it. `before`: what was already wrong before the updates (None: tell it).
pub fn look<G: Guest>(guest: &mut G, name: &str, before: Option<&Health>) -> Result<Health, Stop> {
    let at = |step: Step| move |t: Trouble| step_or_computer(step, t);
    itself(guest)?;
    if !guest.screen(&format!("{name}-login"), minutes(1)).map_err(at(Step::LoginScreen))? {
        return Err(Stop::At(Step::LoginScreen, "the screen shows nothing".into()));
    }
    guest.type_text(&format!("{PASSWORD}\n")).map_err(at(Step::Desktop))?;
    must(guest, Step::Desktop, DESKTOP, 4)?;
    if !guest.screen(&format!("{name}-desktop"), minutes(1)).map_err(at(Step::Desktop))? {
        return Err(Stop::At(Step::Desktop, "the screen shows nothing".into()));
    }
    must(guest, Step::Window, WINDOW, 2)?;
    lock_screen(guest, name)?;
    if let Err(stop) = must(guest, Step::Network, NETWORK, 3) {
        let ours = matches!(stop, Stop::At(..)) && !guest.online();
        return Err(if ours { Stop::Trouble(Trouble::Computer("this computer is not online itself".into())) } else { stop });
    }
    let tone = format!("TONE={}\n{}", shell::encode(&sound::tone()), include_str!("guest/sound.sh"));
    must(guest, Step::Sound, &tone, 2)?;
    if !guest.heard_the_tone() {
        return Err(Stop::At(Step::Sound, "the sound card did not get the tone".into()));
    }
    let health: Health = guest.ask(HEALTH, minutes(3)).map_err(at(Step::Services))?.text.lines().map(str::to_string).collect();
    if let Some(before) = before {
        let more: Vec<&str> = health.difference(before).map(String::as_str).collect();
        if !more.is_empty() {
            let step = if more.iter().any(|l| l.starts_with("service ")) { Step::Services } else { Step::SelfCheck };
            return Err(Stop::At(step, more.join(", ")));
        }
    }
    Ok(health)
}

/// It covers the desktop, stays for a wrong password and goes for the right one.
fn lock_screen<G: Guest>(guest: &mut G, name: &str) -> Result<(), Stop> {
    let at = |t: Trouble| step_or_computer(Step::LockScreen, t);
    let desktop = format!("{name}-desktop");
    must(guest, Step::LockScreen, LOCK, 2)?;
    // (at rest it is little more than the desktop's wallpaper with a clock. The sign-in comes with the first key, and stays while there
    // is something in it)
    guest.type_text(WRONG_PASSWORD).map_err(at)?;
    if !guest.screen_beside(&format!("{name}-lock"), &desktop, false, minutes(1)).map_err(at)? {
        return Err(Stop::At(Step::LockScreen, "the screen shows nothing, or the desktop still".into()));
    }
    for (password, then) in [("", STILL_LOCKED), (PASSWORD, UNLOCKED)] {
        guest.type_text(&format!("{password}\n")).map_err(at)?;
        must(guest, Step::LockScreen, then, 2)?;
    }
    if !guest.screen_beside(&format!("{name}-unlocked"), &desktop, true, minutes(1)).map_err(at)? {
        return Err(Stop::At(Step::LockScreen, "the desktop is not on the screen again".into()));
    }
    Ok(())
}

/// The login screen is there, and it is the system's own, on its usual kernel: when that does not start, the boot menu can go on with
/// an older version or the other kernel, and all looks well.
pub fn itself<G: Guest>(guest: &mut G) -> Result<(), Stop> {
    let said = must(guest, Step::LoginScreen, STARTED, 4)?;
    if said.contains("the system itself runs") && said.contains("on its usual kernel") {
        return Ok(());
    }
    Err(Stop::At(Step::Restart, format!("something else started: {}", last_lines(&said))))
}

pub fn must<G: Guest>(guest: &mut G, step: Step, script: &str, limit: u64) -> Result<String, Stop> {
    let said = guest.ask(script, minutes(limit)).map_err(|t| step_or_computer(step, t))?;
    if said.code == 0 {
        Ok(said.text)
    } else {
        Err(Stop::At(step, last_lines(&said.text)))
    }
}

pub fn step_or_computer(step: Step, t: Trouble) -> Stop {
    match t {
        Trouble::Guest(said) => Stop::At(step, said),
        t => Stop::Trouble(t),
    }
}

pub fn last_lines(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(15)..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::NETWORK;

    /// How the look at the network ends, how often it asks for a page, and how long it takes, when the page comes at the try GOOD and each one
    /// that fails takes ITS seconds. (The time is made up: nothing waits, and nothing goes out.)
    fn network(good: u32, its: u32) -> (Option<i32>, u32, u32) {
        let around = format!(
            "n=0; curl() {{ n=$((n + 1)); [ $n -ge {good} ] && return; SECONDS=$((SECONDS + {its})); return 28; }}
             sleep() {{ SECONDS=$((SECONDS + $1)); }}; trap 'echo $n $SECONDS' EXIT\n"
        );
        let out = std::process::Command::new("bash").args(["-c", &(around + NETWORK)]).output().unwrap();
        let said = String::from_utf8(out.stdout).unwrap();
        let (tries, seconds) = said.trim().split_once(' ').unwrap();
        (out.status.code(), tries.parse().unwrap(), seconds.parse().unwrap())
    }

    #[test]
    fn the_network_has_more_than_one_try() {
        assert_eq!(network(1, 0).0, Some(0));
        let (code, tries, seconds) = network(3, 15);
        assert_eq!((code, tries), (Some(0), 3), "a break-off and a timeout, then a page");
        assert!((35..40).contains(&seconds), "{seconds}");
        // it ends before `must` takes the guest for one that does not answer, whether the tries fail at once or take their whole time
        for its in [0, 15] {
            let (code, tries, seconds) = network(u32::MAX, its);
            assert!(code == Some(1) && tries >= 6 && (75..=115).contains(&seconds), "{its}: {code:?} {tries} {seconds}");
        }
    }
}
