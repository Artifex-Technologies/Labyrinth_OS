//! labyrinth-stable-driver: the stable 32-bit graphics driver for a computer that has a development version of it.
//!
//! Until LAB-204, Steam's install left it to pacman which 32-bit driver to bring, and pacman takes the first in its lists:
//! `lib32-mesa-git`, a development version, beside the stable 64-bit driver. It works, and no update changes it, because pacman asks before
//! it takes one package away for another. So such a computer's user is asked, once.
//!
//! In three parts, as labyrinth-first-components and for its reasons (first_components.rs). Without an argument, in the user's session
//! (labyrinth-stable-driver.service, which starts only where the package is): a notification with two buttons. Closing it is a no.
//! `start`, as root through pkexec, starts the system's service of the same name. `swap`, as root in that service, updates the system
//! and then changes the driver, in one transaction of pacman's: the download comes first, and no moment is without a driver.
//!
//! Left alone is whoever chose it: with `mesa-git`, or another Mesa in the place of the stable one, its own 32-bit part is the right one,
//! and `lib32-mesa-git` may have been installed by its name. LABYRINTH_HW_SYS and LABYRINTH_HW_LOCK (tests only) as in hardware.rs.

use crate::first_components as first;
use crate::hardware;
use crate::package_hold::{self, Going};
use crate::py::{self, R};
use crate::rollback::PACMAN_LOCK;
use crate::sh::{self, Io};
use crate::update_end;

pub const DOC: &str = include_str!("doc/labyrinth-stable-driver.txt");
const PROG: &str = "labyrinth-stable-driver";
const ME: &str = "/usr/bin/labyrinth-stable-driver";
const UNIT: &str = "labyrinth-stable-driver.service";
const DEVELOPMENT: &str = "lib32-mesa-git";
/// Below the user's state folder once the question was asked.
const TOLD: &str = "stable-driver-told";
/// pacman's number for its question whether one package may go for another (ALPM_QUESTION_CONFLICT_PKG): `--ask` turns the answer to
/// it round, and with --noconfirm that is a no.
const ONE_FOR_ANOTHER: &str = "4";

/// Whether the development version is here because something needed a driver, not because somebody asked for it by its name.
fn came_by_itself() -> bool {
    let (rc, out) = sh::capture(&["pacman", "-Qqd", DEVELOPMENT], Io::Null);
    // (pacman answers with whatever provides a name)
    rc == 0 && String::from_utf8_lossy(&out).trim() == DEVELOPMENT
}

/// The packages that take the development version's place here: Mesa's stable 32-bit part and the drivers of this computer's chips. None
/// where there is nothing to change, or where pacman cannot have them all.
pub fn stable() -> Vec<String> {
    if !came_by_itself() || hardware::provider("mesa").as_deref() != Some("mesa") {
        return vec![];
    }
    let mut names = vec!["lib32-mesa".to_string()];
    // (a 64-bit driver that is here may be another package under that name, nvidia-580xx-utils for nvidia-utils: naming it would have
    // pacman take that one away)
    names.extend(hardware::all_for_steam().into_iter().filter(|n| n.starts_with("lib32-") || hardware::provider(n).is_none()));
    if names.iter().all(|n| hardware::listed(n)) {
        names
    } else {
        vec![]
    }
}

/// The same by hand. pacman asks there itself.
pub fn command(names: &[String]) -> String {
    format!("{} pacman -Syu --asdeps {}", sh::AS_ROOT, names.join(" "))
}

/// The question: whether the stable driver is wanted, or None when no desktop took it.
fn wanted() -> R<Option<bool>> {
    let (title, body) = (
        "Use the stable graphics driver for games?",
        "Steam was installed with a development version of its 32-bit driver. Your games run with either one. Changing it also installs \
         updates and asks for your password.",
    );
    println!("{title} {body}");
    // -t 0: the desktop keeps it with its buttons until it has an answer
    let look = ["notify-send", "-a", "Labyrinth", "-i", "system-software-install", "-t", "0"];
    let answers = ["-A", "stable=Use the stable one", "-A", "keep=Keep this one"];
    let r = py::run(&[&look[..], &answers, &["--", title, body]].concat())?;
    Ok((r.code == 0).then(|| py::strip(&r.stdout) == "stable"))
}

/// What speaks against the change at this moment, for the person who asked for it.
fn not_now() -> R<Option<&'static str>> {
    let parts_to_come = sh::non_empty(&first::list_path()) || first::at_work(first::UNIT);
    let pacman = || sh::exists(&hardware::env_or("LABYRINTH_HW_LOCK", PACMAN_LOCK));
    Ok(if parts_to_come || first::at_work(UNIT) || pacman() {
        Some("Something else is being installed.")
    } else if !first::whole() {
        Some("An earlier update has to be repaired first.")
    } else if !first::online(0.0)? {
        Some("There's no internet connection.")
    } else {
        None
    })
}

/// The session's part. The question counts as asked once there is an end to it: the answer no, or a yes and what became of it. A yes that a
/// restart or a sign-out cuts off is asked for again, as long as the driver was not changed.
fn session() -> R<i32> {
    let folder = py::expanduser(first::STATE);
    let told = py::join(&folder, TOLD);
    if sh::exists(&told) || stable().is_empty() {
        return Ok(0);
    }
    // where that cannot be written down the question would come at every sign-in
    let probe = py::join(&folder, "stable-driver-probe");
    if let Err(e) = py::makedirs(&folder).and_then(|()| py::write_file(&probe, "")) {
        eprintln!("{PROG}: not asked: {}", e.0);
        return Ok(0);
    }
    let _ = sh::rm_f(&probe);
    let asked = || {
        if let Err(e) = py::write_file(&told, "") {
            eprintln!("{PROG}: {}", e.0);
        }
    };
    first::settle();
    // (the next sign-in asks, or the next time the computer comes online)
    if not_now()?.is_some() {
        return Ok(0);
    }
    let Some(yes) = wanted()? else {
        return Ok(0);
    };
    // the answer may have come much later
    let names = stable();
    if !yes || names.is_empty() {
        asked();
        return Ok(0);
    }
    if let Some(why) = not_now()? {
        first::notify("The graphics driver hasn't been changed yet", &format!("{why} You'll be asked again later."))?;
        return Ok(0);
    }
    let not_done =
        |why: &str| first::notify("Couldn't change the graphics driver", &format!("{why} Run this in a terminal: {}", command(&names)));
    let started = first::ask(ME)?;
    if started != Some(0) {
        // (the box goes with the session, and that is no answer)
        if package_hold::going() == Going::Down {
            return Ok(0);
        }
        asked();
        let refused = matches!(started, Some(126 | 127));
        not_done(if refused { "No password was entered." } else { "The change couldn't be started." })?;
        return Ok(i32::from(!refused));
    }
    first::notify("Changing the graphics driver", "Leave your computer on. Updates are installed first.")?;
    while first::at_work(UNIT) {
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
    // a restart ends the service before the last programs of the session
    if package_hold::going() == Going::Down {
        return Ok(0);
    }
    asked();
    let done = !came_by_itself();
    if done {
        first::notify("The stable graphics driver is installed", "Restart Steam and any running games to use it.")?;
    } else {
        not_done("Details: journalctl -u labyrinth-stable-driver.")?;
    }
    first::restart_wanted()?;
    Ok(i32::from(!done))
}

/// The service's part, as root. RUN runs pacman and gives its exit code.
fn swap(stable: &dyn Fn() -> Vec<String>, whole: &dyn Fn() -> bool, run: &mut dyn FnMut(&[String]) -> R<i32>) -> R<i32> {
    if !whole() {
        eprintln!("{PROG}: an earlier update didn't finish, and has to be repaired first: {}", update_end::command());
        return Ok(1);
    }
    if stable().is_empty() {
        println!("nothing to change here");
        return Ok(0);
    }
    // The new driver is built for the system of today, and lists of an earlier day name files that the servers no longer have. The update
    // goes alone: only the change after it is told yes when pacman asks whether one package may go for another
    let rc = run(&["pacman", "-Syu", "--noconfirm"].map(String::from))?;
    if rc != 0 || !whole() {
        return Ok(rc.max(1));
    }
    let names = stable();
    if names.is_empty() {
        return Ok(0);
    }
    // (--asdeps: they are here for Steam, as the one before was, and go with it)
    run(&[&["pacman", "-S", "--needed", "--asdeps", "--noconfirm", "--ask", ONE_FOR_ANOTHER].map(String::from)[..], &names].concat())
}

pub fn main(argv: &[String]) -> i32 {
    sh::set_prog(PROG);
    let args: Vec<&str> = argv.iter().skip(1).map(String::as_str).collect();
    let done = match args[..] {
        [] => session(),
        ["start" | "swap"] if py::geteuid() != 0 => {
            eprintln!("{PROG}: {}", sh::needs_root());
            return 2;
        }
        // not waited for: the password was right, whatever becomes of the update
        ["start"] => py::call(&["systemctl", "start", "--no-block", UNIT]),
        ["swap"] => {
            first::let_go_of(PACMAN_LOCK);
            swap(&stable, &first::whole, &mut |argv| first::run_for(argv, ""))
        }
        ["-h" | "--help"] => {
            print!("{DOC}");
            return 0;
        }
        _ => {
            eprint!("{DOC}");
            return 2;
        }
    };
    done.unwrap_or_else(|c| py::crashed(PROG, &c))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `swap` runs when pacman ends with CODES in turn, and its exit code; HERE: the packages before and after the update.
    fn swapped(codes: &[i32], here: [&[&str]; 2], whole: [bool; 2]) -> (i32, Vec<String>) {
        let ran = std::cell::RefCell::new(vec![]);
        let after = || !ran.borrow().is_empty();
        let names = || here[usize::from(after())].iter().map(|n| n.to_string()).collect();
        let rc = swap(&names, &|| whole[usize::from(after())], &mut |argv| {
            ran.borrow_mut().push(argv.join(" "));
            Ok(codes[ran.borrow().len() - 1])
        });
        (rc.unwrap(), ran.into_inner())
    }

    #[test]
    fn the_system_is_updated_first_and_only_the_change_may_take_a_package_away() {
        let amd: &[&str] = &["lib32-mesa", "vulkan-radeon", "lib32-vulkan-radeon"];
        let update = "pacman -Syu --noconfirm".to_string();
        let change = "pacman -S --needed --asdeps --noconfirm --ask 4 lib32-mesa vulkan-radeon lib32-vulkan-radeon".to_string();
        let fine = [true, true];
        assert_eq!(swapped(&[0, 0], [amd, amd], fine), (0, vec![update.clone(), change.clone()]));
        assert_eq!(swapped(&[0, 1], [amd, amd], fine), (1, vec![update.clone(), change]));
        assert_eq!(swapped(&[1], [amd, amd], fine), (1, vec![update.clone()]), "no update, no change");
        assert_eq!(swapped(&[0], [amd, amd], [true, false]), (1, vec![update.clone()]), "the update left something to repair");
        assert_eq!(swapped(&[0], [amd, &[]], fine), (0, vec![update]), "the update brought it");
        assert_eq!(swapped(&[], [&[], &[]], fine), (0, vec![]));
        assert_eq!(swapped(&[], [amd, amd], [false, true]), (1, vec![]));
    }
}
