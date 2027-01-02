//! labyrinth-start-once: one restore point started at the next start and only then, to look at it before a rollback. Its help is
//! src/doc/labyrinth-start-once.txt; the desktop runs it (Settings > Restore points, docs/CONTRACTS.md).
//!
//! A restore point can be started once when the boot menu has an entry of it that starts as an older version, whose changes to the system go
//! with its session: the keeper's on systemd-boot, and on GRUB those of `grub_snapshots`. On systemd-boot the choice is its own (`bootctl
//! set-oneshot`): a variable of the firmware that systemd-boot deletes before it starts the entry, so that the start after it is the normal
//! one, however the older version ends. When the entry is gone by then, systemd-boot starts what it always does. GRUB has no such thing
//! here; `grub` has what there is instead.
//!
//! polkit lets the person at the computer have the list, and take the choice back, without a question
//! (polkit/org.labyrinth.start-once.policy). So neither takes a word from whoever asks, the list says nothing that the desktop does not show
//! anyway, and what is taken back is only a choice that was made here (`MADE`) and is still the firmware's: what another program chose since
//! then stays, and what was chosen before comes back.
//!
//! Who asks without a question may also do it in a loop, twice at once, or with a key pressed in a terminal in the middle of it. So whoever
//! makes a choice or takes one back does it alone (`Once::alone`), no key and no timer ends or stops this program halfway (`to_the_end`),
//! and what it mounts to look for a hibernated system is in mounts of its own, which go with it (`mounts_of_its_own`).

mod grub;

pub(crate) use grub::ENTRY;

use super::*;
use serde_json::{json, Value};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;

pub const PROG: &str = "labyrinth-start-once";
const DOC: &str = include_str!("../doc/labyrinth-start-once.txt");

/// The entry that systemd-boot starts next, and only then.
const ONE_SHOT: &str = "LoaderEntryOneShot";
/// The choice made here: the restore point, its entry, and what the firmware had before. In memory: a restart uses it up.
const MADE: &str = "/run/labyrinth-start-once.json";
/// Locked by the one that makes a choice or takes one back (`Once::alone`).
const LOCK: &str = "/run/labyrinth-start-once.lock";
/// There while pacman changes packages.
const PACMAN: &str = "/var/lib/pacman/db.lck";

/// What the computer is asked (the tests have a made-up one).
pub(super) struct Once<'a> {
    pub root: String,
    /// What is found of a hibernated system on a btrfs' device, in a subvolume (`hibernation::look_at`)
    pub look: &'a dyn Fn(&str, &str) -> Found,
    /// A program run: its exit code and what it printed
    pub run: &'a dyn Fn(&[&str]) -> (i32, String),
}

/// An entry of an older version in the menu.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    n: u64,
    base: String,
    /// of the snapshot's kernels, the one that has no version of its own in the menu (`boot::menu_version`)
    main: bool,
}

/// The restore point and the kernel of the keeper's entry NAME (`entry_name`). None: it is not one of those.
fn of_keeper(name: &str) -> Option<(u64, &str)> {
    let (n, base) = name.strip_prefix("snapshot-")?.strip_suffix(".conf")?.split_once('-')?;
    Some((n.parse().ok().filter(|_| sh::digits(n))?, base))
}

impl Once<'_> {
    fn p(&self, path: &str) -> String {
        at(&self.root, path)
    }

    /// Why no restore point can be started now, in a sentence for the person at the computer.
    fn why_not(&self) -> Option<String> {
        let line = proc_cmdline(&self.root);
        if boot::volatile_session(&line) {
            return Some("You're already using a restore point. Restart your computer first.".into());
        }
        if sh::exists(&self.p(PENDING)) {
            return Some(
                "Your computer will switch to another version of the system when it restarts. Restart your computer first.".into(),
            );
        }
        if sh::exists(&self.p(PACMAN)) {
            return Some("Software is being installed, updated, or removed. Wait until that's done.".into());
        }
        if sh::exists(&self.p(crate::kernel_modules::REPLACED)) {
            return Some("An update is waiting for a restart. Restart your computer first.".into());
        }
        let hibernated = match hibernation::noted(&self.root, Duration::ZERO) {
            Some(Ok(true)) => true,
            Some(Err(_)) => return Some("Couldn't check whether your computer is hibernated.".into()),
            Some(Ok(false)) | None => match root_device(&line) {
                None => return Some("Couldn't check whether your computer is hibernated.".into()),
                Some(device) => {
                    let system = boot::root_subvolume(&line).unwrap_or_default();
                    match (self.look)(&device, system.trim_matches('/')) {
                        Found::Image(..) => true,
                        // (the older version's own guard says so too and goes on: a swap that can never be read would keep every one away)
                        Found::Nothing | Found::Unknown(_) => false,
                    }
                }
            },
        };
        if hibernated {
            return Some(
                "Your computer was hibernated and hasn't resumed yet. Starting a restore point now could damage your files.".into(),
            );
        }
        if Loader::of(&self.root) == Loader::Grub {
            self.grub_why_not()
        } else {
            None
        }
    }

    /// The older versions in the menu whose image and whose restore point are there.
    fn entries(&self) -> Vec<Entry> {
        if Loader::of(&self.root) == Loader::Grub {
            return self.grub_entries();
        }
        let Ok(id) = boot::os_id(&self.root) else { return vec![] };
        let dir = self.p(ENTRIES);
        let entry = |name: String| {
            let (n, base) = of_keeper(&name)?;
            let text = ours(&id, &name, &format!("{dir}/{name}"))?;
            let there =
                sh::non_empty(&self.p(&format!("/boot{}", uki_file(n, base)))) && sh::is_dir(&self.p(&format!("/.snapshots/{n}/snapshot")));
            let names_it = entry_values(&text, "uki").any(|file| path(file) == path(&uki_file(n, base)));
            let main = entry_values(&text, "version").any(|v| v == n.to_string());
            (there && names_it).then(|| Entry { n, base: base.into(), main })
        };
        names(&dir).into_iter().filter_map(entry).collect()
    }

    /// The kernel to start restore point N with: the one that runs now, when it has that one, else its main one.
    fn base(&self, n: u64) -> Option<String> {
        let release = sh::cat(&self.p("/proc/sys/kernel/osrelease")).unwrap_or_default();
        let base = sh::cat(&self.p(&format!("/usr/lib/modules/{}/pkgbase", release.trim()))).unwrap_or_default();
        let all: Vec<Entry> = self.entries().into_iter().filter(|e| e.n == n).collect();
        let found = all.iter().find(|e| e.base == base.trim()).or_else(|| all.iter().find(|e| e.main)).or(all.first())?;
        Some(found.base.clone())
    }

    /// The restore point that was chosen here and is what the next start starts.
    fn chosen(&self) -> Option<u64> {
        match Loader::of(&self.root) {
            // (what is not in the menu any more can still start: GRUB does not look there)
            Loader::Grub => self.grub_chosen(),
            // (one whose entry has left the menu since is not what starts, nor one that was deleted and whose entry is still there)
            Loader::SystemdBoot => self.made().map(|m| m.0).filter(|_| self.in_menu()),
        }
    }

    /// What was chosen here and is what the firmware has: the restore point, and what the firmware had before.
    fn made(&self) -> Option<(u64, String)> {
        let made: Value = serde_json::from_str(&sh::cat(&self.p(MADE))?).ok()?;
        let entry = made["entry"].as_str()?.to_ascii_lowercase();
        (chosen(&self.root, ONE_SHOT)? == entry).then_some((made["number"].as_u64()?, made["before"].as_str()?.to_string()))
    }

    /// Whether the menu still has the entry that the firmware has for the next start. (The one of another kernel of the same restore point
    /// is not it.)
    fn in_menu(&self) -> bool {
        chosen(&self.root, ONE_SHOT).is_some_and(|next| self.has(&next))
    }

    /// Whether the keeper's entry NAME is in the menu and can start.
    fn has(&self, name: &str) -> bool {
        self.entries().iter().any(|e| entry_name(e.n, &e.base).eq_ignore_ascii_case(name))
    }

    /// The menu of the older versions follows the snapshots now. A choice that cannot start any more is taken back, but for one whose
    /// entry is still to be made: WAITING has how the names of those begin. What it did, in a sentence. (On systemd-boot whoever calls this
    /// has /boot locked: while a keeper is at work an entry can be away until its image is built anew.)
    pub fn tidy(&self, waiting: &[String]) -> Option<String> {
        match Loader::of(&self.root) {
            Loader::Grub => self.grub_tidy(),
            Loader::SystemdBoot => self.entry_gone(waiting),
        }
    }

    /// The same on systemd-boot, where a choice starts nothing once its entry is gone: the firmware names one that is not there, and the
    /// next start is the system itself. So this is for who asks what is chosen, and for an entry that gets the same name later. And for a
    /// deleted restore point whose entry is still there, as on a /boot that cannot be changed: that start would fail.
    /// (Those WAITING: an entry can be away because its image couldn't be made in this run, and a later one may make it. That an update of
    /// these programs has one of their files missing for a moment takes no entry out of the menu, but a new one can't be made then.)
    fn entry_gone(&self, waiting: &[String]) -> Option<String> {
        let waits = |entry: &str| waiting.iter().any(|w| entry.to_ascii_lowercase().starts_with(&w.to_ascii_lowercase()));
        let gone = || self.made().filter(|_| !self.in_menu() && !chosen(&self.root, ONE_SHOT).is_some_and(|entry| waits(&entry)));
        gone()?;
        // (`hide` has taken all of them out, and `show` brings them back)
        if sh::exists(&self.p(hidden::HIBERNATING)) {
            return None;
        }
        // (a rollback has the snapshots elsewhere meanwhile, so none seems to be there, and the menu stays as it was. It decides on the
        // choice itself when it is done: one that fails leaves it. Its note is there before it lets go of /boot, and goes only when the
        // snapshots are back)
        if sh::exists(&self.p(PENDING)) {
            return None;
        }
        let _alone = self.alone().ok()?;
        let (n, mut before) = gone()?;
        // (an older version that has left the menu as well would not start either)
        if of_keeper(&before).is_some() && !self.has(&before) && !waits(&before) {
            before.clear();
        }
        let there = sh::is_dir(&self.p(&format!("/.snapshots/{n}/snapshot")));
        let why = if there { "its entry is no longer in the boot menu" } else { "it was deleted" };
        let was = format!("Restore point {n} was chosen for the next restart, but {why}");
        if !self.set(&before) {
            return Some(format!(
                "{was}. The firmware didn't save the change, so your normal system starts unless the restore point is back in the boot \
                 menu by then."
            ));
        }
        let _ = sh::rm_f(&self.p(MADE));
        Some(match before.as_str() {
            "" => format!("{was}. Your normal system starts instead."),
            before => format!("{was}. What was set before it starts instead: {before}."),
        })
    }

    /// Whether an older version may ask for the disk's password where the system itself does not: the TPM opens the disk, and only for what
    /// was started as the system itself is (PCR 4 and 8 to 13 have the image that was started, its command line and its start-up image).
    /// So it may when that cannot be read.
    fn may_ask(&self) -> bool {
        let Some(device) = root_device(&proc_cmdline(&self.root)) else { return true };
        let (code, all) = (self.run)(&["lsblk", "-snrpo", "NAME,FSTYPE", &device]);
        let other = |pcr: &Value| pcr.as_u64().is_none_or(|n| n == 4 || (8..=13).contains(&n));
        let any = |pcrs: &Value| pcrs.as_array().is_some_and(|all| all.iter().any(other));
        let by_image = |token: &Value| match token["type"].as_str() {
            Some("systemd-tpm2") => any(&token["tpm2-pcrs"]) || any(&token["tpm2_pubkey_pcrs"]) || token["tpm2_pcrlock"] == true,
            Some("clevis") => true,
            _ => false,
        };
        let asks = |disk: &str| {
            let (code, header) = (self.run)(&["cryptsetup", "luksDump", "--dump-json-metadata", disk]);
            let header: Option<Value> = serde_json::from_str(&header).ok().filter(|_| code == 0);
            header.is_none_or(|h| h["tokens"].as_object().is_some_and(|tokens| tokens.values().any(by_image)))
        };
        code != 0 || all.lines().filter_map(|l| l.strip_suffix(" crypto_LUKS")).any(asks)
    }

    /// Nobody else makes a choice or takes one back while what this gives is open: a choice is in two places, and what is between one of its
    /// steps and the next would count as something else. It waits for as long as another one is at it, which is not long: only root can
    /// open the file, and who may start this program without a question cannot stop it (`to_the_end`). (`list` does not wait. In the middle
    /// of a change it finds two places that do not fit together, and says that nothing is chosen.)
    fn alone(&self) -> Result<fs::File, String> {
        let wrong = |e: io::Error| format!("{LOCK}: {e}");
        let file = fs::File::options().create(true).append(true).mode(0o600).open(self.p(LOCK)).map_err(wrong)?;
        while unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::Interrupted {
                return Err(wrong(e));
            }
        }
        Ok(file)
    }

    /// The answer to `list`, one line of JSON.
    pub fn list(&self) -> String {
        let mut points: Vec<u64> = self.entries().iter().map(|e| e.n).collect();
        points.sort_unstable_by(|a, b| b.cmp(a));
        points.dedup();
        let why = if points.is_empty() { None } else { self.why_not() };
        let password = !points.is_empty() && self.may_ask();
        json!({ "points": points, "why": why, "chosen": self.chosen(), "password": password }).to_string()
    }

    /// Restore point N is what the next start starts, once.
    pub fn choose(&self, n: u64) -> Result<(), String> {
        let _alone = self.alone()?;
        if let Some(why) = self.why_not() {
            return Err(why);
        }
        let base = self.base(n).ok_or("This restore point isn't in the boot menu.")?;
        if Loader::of(&self.root) == Loader::Grub {
            return self.grub_choose(n, &base);
        }
        let entry = entry_name(n, &base);
        // (a second choice here: what was before the first one is what comes back)
        let before = self.made().map_or_else(|| self.one_shot(), |m| m.1);
        let first = sh::cat(&self.p(MADE));
        let made = json!({ "number": n, "entry": entry, "before": before }).to_string();
        sh::replace_file(&self.p(MADE), made.as_bytes(), 0o600, None).map_err(|e| format!("{MADE}: {e}"))?;
        let (code, _) = (self.run)(&["bootctl", "set-oneshot", &entry]);
        if code == 0 && self.made().is_some() {
            return Ok(());
        }
        // (when the firmware still has the first choice, that one stays to be seen and taken back)
        let got_in = self.made().is_some();
        if got_in {
            self.set(&before);
        }
        let _ = match first.filter(|_| !got_in) {
            Some(first) => sh::replace_file(&self.p(MADE), first.as_bytes(), 0o600, None),
            None => sh::rm_f(&self.p(MADE)).map(drop),
        };
        Err("Your computer's firmware didn't save the choice.".into())
    }

    /// What the firmware has now ("" for nothing), as it is written there.
    fn one_shot(&self) -> String {
        let raw = fs::read(self.p(&format!("{LOADER_VARIABLES}/{ONE_SHOT}-{LOADER_VENDOR}"))).ok();
        raw.and_then(|raw| efi_string(&raw)).unwrap_or_default()
    }

    /// The firmware has ENTRY for the next start, or nothing when that is empty.
    fn set(&self, entry: &str) -> bool {
        (self.run)(&["bootctl", "set-oneshot", entry]).0 == 0
    }

    /// The choice that was made here taken back. What another program chose since then stays.
    pub fn cancel(&self) -> Result<(), String> {
        let _alone = self.alone()?;
        if Loader::of(&self.root) == Loader::Grub {
            return self.grub_cancel();
        }
        if let Some((_, before)) = self.made() {
            if !self.set(&before) {
                return Err("Couldn't cancel it: your computer's firmware didn't save the change.".into());
            }
        }
        sh::rm_f(&self.p(MADE)).map_err(|e| format!("{MADE}: {e}"))
    }

    /// The same for a rollback on systemd-boot, which has said what the next start is. It goes by the firmware: whichever older version that
    /// has is not started, also when `MADE` is gone (on the USB stick). Anything else there stays. Whether there was one; Err: it is still there.
    pub fn rolled_back(&self) -> Result<bool, String> {
        let alone = self.alone();
        let older = || of_keeper(&self.one_shot()).is_some();
        if !older() {
            return Ok(false);
        }
        let _alone = alone?;
        let before = self.made().map(|m| m.1).filter(|b| of_keeper(b).is_none()).unwrap_or_default();
        self.set(&before);
        // (what the firmware has decides: Ctrl+C in the rollback's terminal can end bootctl when its work is done)
        if older() {
            return Err("your computer's firmware didn't save the change".into());
        }
        let _ = sh::rm_f(&self.p(MADE));
        Ok(true)
    }
}

/// This computer.
fn here() -> Once<'static> {
    Once {
        root: String::new(),
        look: &|device, system| hibernation::look_at(device, system, Duration::ZERO),
        run: &|argv| {
            let (code, out) = sh::capture(argv, Io::Null);
            (code, String::from_utf8_lossy(&out).into_owned())
        },
    }
}

/// For who has just changed the menu of the older versions: the keeper, with /boot locked, and `grub_snapshots` on GRUB. What it did, in a
/// sentence.
pub fn menu_changed(waiting: &[String]) -> Option<String> {
    here().tidy(waiting)
}

/// For a rollback and its undo at their end, on systemd-boot (`Once::rolled_back`). What to say.
pub fn rolled_back() -> Option<String> {
    match here().rolled_back() {
        Ok(false) => None,
        Ok(true) => Some("The one-time start of a restore point that you set up earlier was canceled.".into()),
        Err(e) => Some(format!(
            "Couldn't cancel the one-time start you set up earlier: {e}. That restore point starts first. Restart once more after that to \
             get to the system you went back to."
        )),
    }
}

/// No key in the terminal and no terminal that closes ends this program halfway, or stops it while others wait for it. Nor does a timer
/// that was set before it was started, or a limit on the size of a file: both stay with a process that becomes root's. Root still can.
/// The programs started from here ignore the same signals, and are to: one that was ended would count as failed. None of them asks
/// anything or runs for long.
fn to_the_end() {
    let keys = [libc::SIGINT, libc::SIGQUIT, libc::SIGHUP, libc::SIGTSTP, libc::SIGTTIN, libc::SIGTTOU];
    for signal in keys.into_iter().chain([libc::SIGALRM, libc::SIGVTALRM, libc::SIGPROF, libc::SIGXFSZ]) {
        unsafe { libc::signal(signal, libc::SIG_IGN) };
    }
}

/// From here on nobody else sees what this program mounts, and it is gone when this program is, however it ends.
fn mounts_of_its_own() -> io::Result<()> {
    let none = std::ptr::null();
    let done = unsafe {
        libc::unshare(libc::CLONE_NEWNS) == 0
            && libc::mount(none, c"/".as_ptr(), none, libc::MS_REC | libc::MS_SLAVE, std::ptr::null()) == 0
    };
    if done {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// ARGS without the program's own name. Each thing that polkit lets a person do has a first word of its own: pkexec takes the first action
/// that fits the program, in no order, and one that names no word fits them all.
pub fn main(args: &[String]) -> i32 {
    sh::set_prog(PROG);
    let once = here();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let work: &dyn Fn() -> Result<(), String> = match words[..] {
        ["-h" | "--help"] => {
            print!("{DOC}");
            return 0;
        }
        ["list"] => &|| {
            println!("{}", once.list());
            Ok(())
        },
        ["cancel"] => &|| once.cancel(),
        ["--grub"] => &|| {
            print!("{}", once.grub_block().unwrap_or_default());
            Ok(())
        },
        ["set", n] if sh::digits(n) => &|| once.choose(n.parse().map_err(|_| "There's no such restore point.")?),
        _ => {
            eprint!("{DOC}");
            return 2;
        }
    };
    if sh::euid() != 0 {
        eprintln!("{PROG}: {}", sh::needs_root());
        return 1;
    }
    // Who starts this may have told the kernel not to keep its processes' exit codes, and that goes on to every program from here: each
    // would count as failed, also a mount that was made.
    unsafe { libc::signal(libc::SIGCHLD, libc::SIG_DFL) };
    // (`--grub` only reads, for a person who may end grub-mkconfig as ever)
    if words[0] != "--grub" {
        to_the_end();
    }
    // Only these look at the disk. A container or a chroot can refuse this, and grub.cfg is written there too; and a choice is taken back
    // wherever that can be done.
    if ["list", "set"].contains(&words[0]) {
        if let Err(e) = mounts_of_its_own() {
            eprintln!("{PROG}: couldn't set up its own mounts to look at the disk: {e}");
            return 1;
        }
    }
    match work() {
        Ok(()) => 0,
        Err(why) => {
            eprintln!("{why}");
            1
        }
    }
}
