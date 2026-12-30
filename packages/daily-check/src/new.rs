//! A new install, looked at (LAB-105): for a pull request, whose own code is in the image. The image is installed unattended, the new
//! system starts, goes through every look of look.rs, and starts once more. No updates: those are the daily check's.
//!
//! A look that fails is tried once more from the same new install: a slow moment of the computer is no fault of the image's. What
//! fails twice, wherever, has failed.

use std::path::Path;

use crate::guest::{Disk, Guest, Trouble};
use crate::look::{itself, look, minutes, step_or_computer, Health, Stop};
use crate::result::Step;

#[derive(Debug, PartialEq)]
pub enum Found {
    Passed,
    /// The first try failed at this step, the second did not.
    Unsteady(Step),
    /// The image does not install.
    NoInstall,
    /// Twice; at this step the second time.
    Failed(Step),
    /// The computer cannot run the VM, or is not online: nothing is known about the image.
    NotChecked,
}

impl Found {
    pub fn sentence(&self) -> String {
        match self {
            Found::Passed => "The new system passed.".into(),
            Found::Unsteady(step) => format!("The new system passed at the second try. The first one failed at {}.", step.word()),
            Found::NoInstall => "The image does not install.".into(),
            Found::Failed(step) => format!("The new system failed twice, at {}.", step.word()),
            Found::NotChecked => "Nothing is known about the image: the check could not be made here.".into(),
        }
    }
}

/// The disks are made in `work`; day::clear() takes them away. `say` hears what went wrong.
pub fn check<G: Guest>(guest: &mut G, image: &Path, work: &Path, say: &mut dyn FnMut(&str)) -> Found {
    say("a new install from the image");
    let new = Disk::named(work, "new");
    match guest.install(image, &new) {
        Ok(()) => {}
        Err(Trouble::Guest(said)) => {
            say(&format!("the image does not install: {said}"));
            return Found::NoInstall;
        }
        Err(Trouble::Computer(said)) => return not_checked(&said, say),
    }
    let mut first = None;
    for n in 1..=2 {
        say(&format!("try {n}: the new system"));
        let end = attempt(guest, &new, &Disk::named(work, &format!("try-{n}")), n);
        // (whatever happened, the next one starts with no VM running)
        let stopped = guest.stop().map_err(|t| step_or_computer(Step::Restart, t));
        match end.and(stopped) {
            Ok(()) => return first.map_or(Found::Passed, Found::Unsteady),
            Err(Stop::At(step, said)) => {
                say(&format!("try {n} failed at {}: {said}", step.word()));
                if first.replace(step).is_some() {
                    return Found::Failed(step);
                }
            }
            Err(Stop::Trouble(t)) => return not_checked(&format!("{t:?}"), say),
        }
    }
    unreachable!("the second try returns")
}

fn not_checked(why: &str, say: &mut dyn FnMut(&str)) -> Found {
    say(&format!("not checked: {why}"));
    Found::NotChecked
}

fn attempt<G: Guest>(guest: &mut G, new: &Disk, disk: &Disk, n: u32) -> Result<(), Stop> {
    let at = |step: Step| move |t: Trouble| step_or_computer(step, t);
    guest.fork(new, disk)?;
    guest.start(disk).map_err(at(Step::Restart))?;
    // on a new system nothing has failed before: each fault counts
    look(guest, &format!("try-{n}"), Some(&Health::new()))?;
    // the first start of all does what no later one does again
    guest.restart().map_err(at(Step::Restart))?;
    itself(guest)?;
    if !guest.screen(&format!("try-{n}-again"), minutes(1)).map_err(at(Step::LoginScreen))? {
        return Err(Stop::At(Step::LoginScreen, "the screen shows nothing".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk::{PASSWORD, WRONG_PASSWORD};
    use crate::fake::{gone, Fake, Wrong};
    use crate::look::{HEALTH, LOCK, NETWORK, STARTED, STILL_LOCKED, UNLOCKED};

    fn checked(guest: &mut Fake) -> (Found, String) {
        let mut said = String::new();
        let found = check(guest, Path::new("x.iso"), Path::new("/nowhere"), &mut |s| said += &format!("{s}\n"));
        assert!(guest.on.is_none(), "no VM is left running");
        (found, said)
    }

    /// Nothing that failed: the made-up VM otherwise has a service that has always been bad.
    fn sound() -> Fake {
        Fake::with("", HEALTH, Wrong::Says(0, ""))
    }

    #[test]
    fn a_new_system_that_is_in_order() {
        let mut g = sound();
        assert_eq!(checked(&mut g).0, Found::Passed);
        assert_eq!(g.did, ["install new", "fork new try-1"]);
        assert!(g.again, "it started a second time");
        let typed = format!("{PASSWORD}\n{WRONG_PASSWORD}\n{PASSWORD}\n");
        assert_eq!(g.typed.concat(), typed, "sign in, not unlocked, unlocked");
    }

    #[test]
    fn every_fault_of_a_new_system_counts() {
        let (found, said) = checked(&mut Fake::default());
        assert_eq!(found, Found::Failed(Step::Services), "{said}");
        assert!(said.contains("known-bad.service"), "{said}");
        for (script, wrong, step) in [
            ("START", gone(), Step::Restart),
            ("RESTART", gone(), Step::Restart),
            ("STOP", gone(), Step::Restart),
            (STARTED, Wrong::Says(1, "no login screen\n"), Step::LoginScreen),
            (STARTED, Wrong::Says(0, "the system itself runs\non the kernel 6.18.2-lts\n"), Step::Restart),
            (LOCK, gone(), Step::LockScreen),
            (STILL_LOCKED, Wrong::Says(1, "a wrong password opens it\n"), Step::LockScreen),
            (UNLOCKED, Wrong::Says(1, ""), Step::LockScreen),
            (HEALTH, Wrong::Says(0, "fault AppArmor\n"), Step::SelfCheck),
        ] {
            let mut g = Fake::with("try", script, wrong).and("", HEALTH, Wrong::Says(0, ""));
            let (found, said) = checked(&mut g);
            assert_eq!(found, Found::Failed(step), "{said}");
            assert_eq!(g.did, ["install new", "fork new try-1", "fork new try-2"], "the second try begins anew too");
        }
        let mut g = Fake { dark: vec!["try-1-again", "try-2-again"], ..sound() };
        assert_eq!(checked(&mut g).0, Found::Failed(Step::LoginScreen));
    }

    #[test]
    fn a_first_try_that_failed_is_told() {
        let mut g = Fake::with("try-1", LOCK, Wrong::Says(1, "")).and("", HEALTH, Wrong::Says(0, ""));
        let (found, _) = checked(&mut g);
        assert_eq!(found, Found::Unsteady(Step::LockScreen));
        assert!(found.sentence().contains("passed at the second try") && found.sentence().contains("lock-screen"));
        // no two ways to fail are a pass
        let mut g = Fake::with("try-1", LOCK, gone()).and("try-2", "RESTART", gone()).and("", HEALTH, Wrong::Says(0, ""));
        assert_eq!(checked(&mut g).0, Found::Failed(Step::Restart));
    }

    #[test]
    fn an_image_that_does_not_install_and_a_computer_that_cannot_look() {
        let mut g = Fake::with("", "INSTALL", gone());
        assert_eq!(checked(&mut g).0, Found::NoInstall);
        assert_eq!(g.did, ["install new"]);
        let computer = || Wrong::Trouble(Trouble::Computer("QEMU ended".into()));
        for what in ["INSTALL", "START", LOCK, "RESTART", "STOP"] {
            assert_eq!(checked(&mut Fake::with("", what, computer()).and("", HEALTH, Wrong::Says(0, ""))).0, Found::NotChecked, "{what}");
        }
        let mut g = Fake { offline: true, ..Fake::with("try", NETWORK, Wrong::Says(1, "")) };
        assert_eq!(checked(&mut g).0, Found::NotChecked);
    }
}
