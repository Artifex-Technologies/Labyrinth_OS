//! What a rollback or an undo left in another system than @: the snapshot collection and the swap subvolume, which belong in the
//! system that starts (LAB-210).
//!
//! Version 1.1.0 does not move the swap subvolume, neither from its USB stick nor in a system that is itself back at that version. A
//! power cut between two steps of the switch leaves both behind, and so does a move that failed. The system then has no snapshots, or
//! it starts without its swap file and cannot hibernate; and whoever deletes the system set aside deletes them too.
//!
//! `status` says where they are, and `labyrinth-rollback finish` moves them, by a rename each (`move_nested`). A start does the same
//! by itself (labyrinth-rollback-finish.service, before the swap is turned on and before snapper) when nothing about it is in doubt:
//! the system goes by that subvolume and has nothing in its place, exactly one other system has it, no rollback or undo waits for its
//! restart or was cut short, and the swap file is one, holds no image of a hibernated system and is not in use. Else it moves nothing,
//! says why in the journal, and the command does it. /boot is not mounted yet at that time, so whether it has another system's images
//! is seen by the kernel that runs. (A rollback that was cut short between the switch and the moves, to a system with the same kernel,
//! looks on the disk like one of version 1.1.0 that ended. The start goes on with it, which is right for both.)
//!
//! Until then the check for a hibernated system looks for the swap file where it is (`hibernation::look`).

use super::*;
use crate::hibernation::{head, header, Header};

/// The subvolumes that belong in the system that starts, by name, and what is in them.
const NESTED: [(&str, &str); 2] = [(".snapshots", "collection of restore points"), (SWAP, "swap file")];

/// The command that moves them, for somebody at the running system.
pub const FINISH: &str = "run0 labyrinth-rollback finish";

/// The name that the recovery guide gave a system which somebody sets aside by hand, before `@rolled-back-by-hand`.
const BY_HAND: &str = "@set-aside";

/// Whether the subvolume NAME at the top is a system that a rollback, an undo or the recovery guide set aside, or the copy that a rollback
/// made.
pub fn is_other(name: &str) -> bool {
    name.starts_with("@broken-") || name.starts_with("@rolled-back-") || [NEXT, BY_HAND].contains(&name)
}

/// One of `NESTED` that @ does not have.
pub struct Left {
    pub name: &'static str,
    pub what: &'static str,
    /// the systems that have it, by name
    pub places: Vec<String>,
}

/// What @ at TOP does not have and another system there does.
pub fn left(ops: &dyn Ops, top: &str) -> Vec<Left> {
    let has = |system: &str, name: &str| ops.is_subvol(&format!("{top}/{system}/{name}"));
    let others = sh::glob(top, is_other);
    let places = |name: &str| others.iter().map(|p| sh::base(p)).filter(|s| has(s, name)).map(String::from).collect();
    let lacking = NESTED.into_iter().filter(|(name, _)| !has("@", name));
    lacking.map(|(name, what)| Left { name, what, places: places(name) }).filter(|l| !l.places.is_empty()).collect()
}

/// What turns a swap file on that the system's fstab does not name, or makes a new one.
const HIBERNATION: &str = "run0 labyrinth-install-bootfinish hibernation";

/// Where the subvolume NAME of `NESTED` is as long as it is in PLACE, what that means for the system at TO, and the COMMAND that moves it.
pub fn stays(name: &str, place: &str, to: &str, command: &str) -> String {
    let (file, then, end) = if name == SWAP {
        (
            format!("swap file stays in {place}/{SWAP}/swapfile"),
            format!("starts without it and can't hibernate until it's moved into @, and deleting {place} would delete it too"),
            match swap_files(to) {
                Ok(files) if !files.is_empty() => "Once it's moved, it's turned on the next time you start your computer.\n".to_string(),
                Ok(_) => format!("Its /etc/fstab doesn't name it. Once it's moved, run this in that system to turn it on: {HIBERNATION}\n"),
                Err(why) => format!("Can't tell whether it's turned on at the next start once it's moved: its {why}.\n"),
            },
        )
    } else {
        (
            format!("collection of restore points stays in {place}/{name}"),
            format!("has no restore points until the collection is moved into @, and deleting {place} would delete them all too"),
            String::new(),
        )
    };
    format!("The {file}.\nThe system {then}.\nTo move it: {command}\n{end}")
}

/// `finish` as it is typed for the partition of this run: from the rescue stick, where one is root already, with its name.
pub fn command(st: &St) -> String {
    match st.ops.runs_beside(&format!("{}/@", st.top)) {
        true => FINISH.into(),
        false => format!("labyrinth-rollback --device {} finish", st.device),
    }
}

/// What `status` says of everything that is left behind.
pub fn behind(st: &St) -> String {
    let command = command(st);
    let each = |l: &Left| {
        let from = |place: &String| if l.places.len() > 1 { format!("{command} {place}") } else { command.clone() };
        l.places.iter().map(|p| stays(l.name, p, &format!("{}/@", st.top), &from(p))).collect::<String>()
    };
    left(&*st.ops, &st.top).iter().map(each).collect()
}

/// The end of a message that there are no snapshots: where they are, when another system has them.
pub fn elsewhere(st: &St) -> String {
    let collection = left(&*st.ops, &st.top).into_iter().find(|l| l.name == ".snapshots");
    collection.map_or_else(String::new, |l| {
        let name = if l.places.len() > 1 { " NAME" } else { "" };
        format!(
            ". The collection of restore points is in {}: '{}{name}' moves it back into the system",
            l.places.join(" and "),
            command(st)
        )
    })
}

/// Why the subvolume NAME cannot move into @: something is there. (An empty folder is what a snapshot has in the place of a subvolume.)
fn taken(top: &str, name: &str) -> Option<String> {
    let place = format!("{top}/@/{name}");
    match fs::symlink_metadata(&place) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => Some(format!("@/{name} can't be read: {e}")),
        Ok(m) if m.is_dir() && fs::read_dir(&place).is_ok_and(|mut d| d.next().is_none()) => None,
        Ok(_) => Some(format!("@/{name} has something else in it, which you need to check first")),
    }
}

/// `finish`: what is left behind moved into @, after a yes. With the name of a system: what that one has.
pub fn finish(st: &mut St) -> Res<()> {
    mount_to_change(st)?;
    move_all(st)
}

/// What `finish` moves, each from one place, and why it does not move the rest. Err: why nothing is moved.
pub fn chosen(st: &St) -> Result<(Vec<Left>, Vec<String>), String> {
    let mut all = left(&*st.ops, &st.top);
    if !st.arg.is_empty() {
        all.iter_mut().for_each(|l| l.places.retain(|p| *p == st.arg));
        all.retain(|l| !l.places.is_empty());
        if all.is_empty() {
            return Err(format!("{} has nothing that the system (@) is missing; see: labyrinth-rollback status", st.arg));
        }
    }
    let why = |l: &Left| match (l.places.len(), taken(&st.top, l.name)) {
        (1, None) => None,
        (1, Some(why)) => Some(format!("the {} stays in {}: {why}", l.what, l.places[0])),
        _ => Some(format!("more than one system has a {}: {}. Choose one: {} NAME", l.what, l.places.join(", "), command(st))),
    };
    let stay: Vec<String> = all.iter().filter_map(why).collect();
    all.retain(|l| why(l).is_none());
    if all.is_empty() && !stay.is_empty() {
        return Err(stay.join("; "));
    }
    Ok((all, stay))
}

/// What the system lacks although there is nothing to move: no other one has it. "" when it has all that it goes by.
pub fn nowhere(st: &St) -> String {
    let one = |(name, what): (&str, &str)| {
        let new = if name == SWAP { format!(". To make a new one, run this in that system: {HIBERNATION}") } else { String::new() };
        format!("the system (@) has no {what}, and no other system on {} has one{new}", st.device)
    };
    lacks(&format!("{}/@", st.top), &|p| st.ops.is_subvol(p)).into_iter().map(one).collect::<Vec<_>>().join("; ")
}

/// `finish` once the partition is mounted.
pub fn move_all(st: &mut St) -> Res<()> {
    let top = st.top.clone();
    let (all, mut wrong) = chosen(st).or_else(|why| die(&format!("{why}; nothing was changed")))?;
    if all.is_empty() {
        let lacks = nowhere(st);
        if !lacks.is_empty() {
            return die(&lacks);
        }
        say(&format!("There's nothing left to move on {}: the system (@) already has everything the others could give it.", st.device));
        return Ok(());
    }
    say(&format!("Move what a rollback left behind on {} into the system (@):", st.device));
    for (n, l) in all.iter().enumerate() {
        say(&format!("  {}. the {}, from {}", n + 1, l.what, l.places[0]));
    }
    wrong.iter().for_each(|why| say(&format!("Can't move everything: {why}")));
    if st.dry {
        say("Dry run: nothing was changed.");
        return Ok(());
    }
    confirm(st, "It takes effect right away.")?;
    for l in &all {
        let place = &l.places[0];
        match move_nested(&*st.ops, &format!("{top}/{place}"), &format!("{top}/@"), l.name) {
            Ok(()) => st.ops.note(&format!("finish: moved {place}/{0} to @/{0}", l.name)),
            Err(e) => wrong.push(format!("the {} stays in {place}: {}", l.what, plain(&top, &e))),
        }
    }
    if let Err(e) = st.ops.flush(&top) {
        wrong.push(format!("the change couldn't be written to {}: {e}", st.device));
    }
    swap_follows(st, false);
    if !wrong.is_empty() {
        let why = wrong.join("; ");
        st.ops.note(&format!("finish: {why}"));
        return die(&why);
    }
    say(&match (all.iter().any(|l| l.name == SWAP), swap_files(&format!("{top}/@"))) {
        (false, _) => "Done.".into(),
        (true, Ok(files)) if !files.is_empty() => "Done. The swap file is turned on the next time you start your computer.".into(),
        (true, Ok(_)) => {
            format!("Done. The system's /etc/fstab doesn't name the swap file. To turn it on, run this in that system: {HIBERNATION}")
        }
        (true, Err(why)) => format!("Done. Can't tell whether the swap file is turned on at the next start: the system's {why}."),
    });
    let _ = write!(std::io::stdout(), "{}", other_kernels(st, ""));
    Ok(())
}

/// The swap files in the swap subvolume that the fstab of the system at ROOT names, by their paths in that system. (None where it mounts
/// something else there: the file is in that.) Err: why it cannot be read.
pub fn swap_files(root: &str) -> Result<Vec<String>, String> {
    let fstab = boot::fstab(root)?;
    if boot::fstab_fields(&fstab).any(|f| f.get(1).is_some_and(|point| *point == format!("/{SWAP}"))) {
        return Ok(vec![]);
    }
    let swaps = boot::fstab_fields(&fstab).filter(|f| f.get(2).is_some_and(|kind| kind == "swap"));
    Ok(swaps.map(|f| f[0].clone()).filter(|file| file.starts_with(&format!("/{SWAP}/"))).collect())
}

/// What the system at ROOT goes by and does not have, of `NESTED`: the snapshot collection when snapper is set up for it, and the swap
/// subvolume when its fstab names a file in there. (Not when that cannot be read: nothing is moved without a question then.)
pub fn lacks(root: &str, is_subvol: &dyn Fn(&str) -> bool) -> Vec<(&'static str, &'static str)> {
    // (the folder may be closed to who asks: the file is there then as far as anybody knows)
    let gone = |file: &String| fs::symlink_metadata(at(root, file)).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
    let snapshots = sh::exists(&at(root, "/etc/snapper/configs/root")) && !is_subvol(&at(root, "/.snapshots"));
    let lacks = [snapshots, swap_files(root).unwrap_or_default().iter().any(gone)];
    NESTED.into_iter().zip(lacks).filter(|(_, lacks)| *lacks).map(|(one, _)| one).collect()
}

/// What a start goes by; the tests have their own.
pub struct Start<'a> {
    /// the root of the system that runs
    pub root: &'a str,
    /// the version of its kernel
    pub release: &'a str,
    /// `PENDING`
    pub pending: &'a str,
    /// /proc/swaps
    pub swaps: &'a str,
}

impl Start<'_> {
    /// Why nothing at all is moved without a question: the systems at TOP are not what a rollback or an undo makes of them.
    fn doubt(&self, top: &str) -> Option<String> {
        if sh::exists(self.pending) || !same(&at(self.root, "/"), &format!("{top}/@")) {
            return Some("a rollback or an undo waits for the restart".into());
        }
        let copy = |path: &String| sh::base(path) == NEXT || own_copy(top, sh::base(path));
        if let Some(path) = sh::glob(top, is_other).iter().find(|path| copy(path)) {
            return Some(format!("a rollback or an undo was interrupted: {} is a copy that it made", sh::base(path)));
        }
        let own = boot::kernels(self.root).iter().any(|(_, version)| version == self.release);
        (!own).then(|| "the kernel that runs is none of this system's own: a rollback or an update was interrupted".into())
    }

    /// The same for the swap subvolume of the system at DIR.
    fn swap_doubt(&self, dir: &str) -> Option<String> {
        // (a line of /proc/swaps begins with the path; one that leads nowhere may be any file)
        let used = fs::read_to_string(self.swaps).unwrap_or_default();
        let used: Vec<String> = boot::fstab_fields(&used).filter(|f| f[1] == "file").map(|f| at(self.root, &f[0])).collect();
        let files = match swap_files(self.root) {
            Ok(files) => files,
            Err(why) => return Some(why),
        };
        files.iter().map(|file| at(dir, file)).find_map(|file| match head(&file, 0).map(|b| header(&b)) {
            Ok(Header::Swap) => used.iter().any(|u| !sh::exists(u) || same(u, &file)).then(|| "it is in use".into()),
            Ok(Header::Image(_)) => Some("it holds the image of a hibernated system".into()),
            Ok(_) => Some("it doesn't start as a swap file does".into()),
            Err(e) => Some(format!("it can't be read: {e}")),
        })
    }

    /// What the system LACKS moved into it, when nothing is in doubt; else nothing is. In words for the journal.
    pub fn moves(&self, ops: &dyn Ops, top: &str, lacks: &[(&str, &str)]) -> Vec<String> {
        let doubt = self.doubt(top);
        let one = |l: Left| {
            let (dir, places) = (format!("{top}/{}", l.places[0]), l.places.join(" and "));
            let why = doubt
                .clone()
                .or_else(|| (l.places.len() > 1).then(|| "only one of them can be the right one".into()))
                .or_else(|| taken(top, l.name))
                .or_else(|| self.swap_doubt(&dir).filter(|_| l.name == SWAP))
                .or_else(|| move_nested(ops, &dir, &format!("{top}/@"), l.name).err().map(|e| plain(top, &e)));
            match why {
                None => format!("moved the {} into the system: a rollback had left it in {places}", l.what),
                Some(why) => {
                    let (have, them, name) = if l.places.len() > 1 { ("each have", "both", " NAME") } else { ("has", "it", "") };
                    format!(
                        "the system has no {}. {places} {have} one, and this start leaves {them} there: {why}. To move it: {FINISH}{name}",
                        l.what
                    )
                }
            }
        };
        left(ops, top).into_iter().filter(|l| lacks.contains(&(l.name, l.what))).map(one).collect()
    }
}

/// `finish --at-start` (labyrinth-rollback-finish.service): what this system lacks moved into it without a question (`Start::moves`).
pub fn at_start(st: &mut St) -> Res<()> {
    let lacks = lacks("", &|p| st.ops.is_subvol(p));
    // (a computer without a swap file comes by here at each start)
    if lacks.is_empty() {
        return Ok(());
    }
    let Some(device) = root_device() else { return Ok(()) };
    st.device = device;
    st.only = Some(only_one(LOCK).or_else(|e| die(&e))?);
    mount_with(st, "rw")?;
    let release = crate::kernel_modules::release();
    let start = Start { root: "", release: &release.to_string_lossy(), pending: PENDING, swaps: "/proc/swaps" };
    let said = start.moves(&*st.ops, &st.top, &lacks);
    said.iter().for_each(|line| warn(line));
    if let Err(e) = st.ops.flush(&st.top) {
        return die(&format!("nothing can be written to {}: {e}", st.device));
    }
    Ok(())
}
