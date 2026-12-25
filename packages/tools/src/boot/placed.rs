//! What labyrinth-boot-keeper has put on /boot of the unified kernel images that the computer starts from, written down on the root
//! (`LIST`): each one's SHA-256, and the start-up image that it is made of. The memory tester has a line too
//! (boot_keeper/programs.rs). /boot has no journal, it is not encrypted, and every other system on the computer writes to it. So
//! each start compares it with this list, and makes again what is not so (boot_keeper/images.rs). An image is in the list before it
//! is in its place, and its line comes from what was written, never from what was read on /boot.

use super::fat::Sound;
use super::{at, image, main_uki, os_id, pe, staged_for, starts_unsigned, write_synced, Loader, Preset, BOOT};
use crate::bootfinish::MEMTEST;
use crate::install_cleanup::pkgbase_ok;
use crate::own_disk::Own;
use crate::quarantine::sha256_file;
use crate::{kernel_modules, sbctl, sh, update_end};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;

/// One line for each image: its SHA-256, what it is made of (`made_of`), and its path.
pub const LIST: &str = "/var/lib/labyrinth/boot/images.list";

/// Which of the main images are not those in the list, a path on each line, for the look that comes right after `labyrinth-boot-keeper
/// check` at a start: nothing in it is good news. A start would read all of them to the end twice otherwise, some seconds each time.
pub const CHECKED: &str = "/run/labyrinth-boot-checked";

/// The images in the list, by their paths.
pub type List = BTreeMap<String, Placed>;

#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    pub sha256: String,
    pub from: String,
}

impl Placed {
    /// The start-up image that it is made of (`start_up_image`).
    pub fn start_up_image(&self) -> &str {
        self.from.split('+').next().unwrap_or_default()
    }

    /// The line of an image that only has to go: nobody asks what it is.
    pub fn unknown() -> Placed {
        Placed { sha256: "-".into(), from: "-".into() }
    }
}

/// What tells the start-up image of kernel BASE at ROOT from every other one that was there: its size and its date. None: there is
/// none.
pub fn start_up_image(root: &str, base: &str) -> Option<String> {
    let m = fs::metadata(at(root, &image(base))).ok()?;
    Some(format!("{}:{}.{:09}", m.len(), m.mtime(), m.mtime_nsec()))
}

/// The same with what an image has got that is signed for the system's own disk.
pub fn made_of(root: &str, base: &str, own: Option<&Own>) -> Option<String> {
    start_up_image(root, base).map(|from| from + &own.map(|own| format!("+{}", own.id())).unwrap_or_default())
}

/// The list of the system at ROOT. Nothing that is odd is in it, and what is not in it is made again.
pub fn read(root: &str) -> List {
    let text = fs::read_to_string(at(root, LIST)).unwrap_or_default();
    let line = |l: &str| match l.splitn(3, ' ').collect::<Vec<_>>()[..] {
        [sha256, from, path] => Some((path.to_string(), Placed { sha256: sha256.into(), from: from.into() })),
        _ => None,
    };
    text.lines().filter_map(line).collect()
}

/// Writes it, and it is on the disk then.
pub fn write(root: &str, list: &List) -> io::Result<()> {
    let text: String = list.iter().map(|(path, p)| format!("{} {} {path}\n", p.sha256, p.from)).collect();
    write_synced(&at(root, LIST), text.as_bytes(), 0o600)
}

/// Whether the image PATH on the /boot of the system at ROOT is the one in its list.
pub fn is_there(root: &str, path: &str) -> bool {
    read(root).get(path).is_some_and(|p| sha256_file(&at(root, path)).is_ok_and(|sha256| sha256 == p.sha256))
}

/// Leaves at ROOT that all main images were read just now, and that the BAD ones are not those in the list.
pub fn checked(root: &str, bad: &[String]) -> io::Result<()> {
    let text: String = bad.iter().map(|path| format!("{path}\n")).collect();
    sh::replace_file(&at(root, CHECKED), text.as_bytes(), 0o600, None)
}

/// What `checked` left at ROOT, and it is gone then: it says nothing about a later moment. None: nobody has read them.
pub fn take_checked(root: &str) -> Option<Vec<String>> {
    let file = at(root, CHECKED);
    let text = fs::read_to_string(&file).ok()?;
    fs::remove_file(&file).ok()?;
    Some(text.lines().map(String::from).collect())
}

/// The kernel that the main image PATH is for, by its name, on a system with the ID.
pub fn kernel_of<'a>(id: &str, path: &'a str) -> Option<&'a str> {
    let name = sh::base(path).strip_prefix(id)?.strip_prefix('-')?.strip_suffix(".efi")?;
    (main_uki(id, name) == path && pkgbase_ok(name)).then_some(name)
}

/// The version of the kernel in the image FILE.
fn version(file: &str) -> Option<String> {
    String::from_utf8(pe::section(file, ".uname").ok()?).ok().filter(|v| !v.is_empty())
}

/// The versions of the kernels in the images that the menu of the system at ROOT finds by itself: the next start can be with any of them,
/// also with one that is not installed any more, or that somebody's own preset names. None where that is not to be told of a main
/// image, or /boot is not mounted. (GRUB starts none of them.)
pub fn versions(root: &str) -> Option<Vec<String>> {
    if Loader::of(root) == Loader::Grub {
        return Some(vec![]);
    }
    if !update_end::boot_is_there(root) {
        return None;
    }
    let (id, dir) = (os_id(root).ok()?, "/boot/EFI/Linux");
    let folder = match fs::read_dir(at(root, dir)) {
        // (another distribution has its images somewhere else, on /efi for one: then none is there, and there never will be)
        Err(e) if e.kind() == io::ErrorKind::NotFound && sh::is_dir(&at(root, BOOT)) => return Some(vec![]),
        folder => folder.ok()?,
    };
    let names = folder.map(|e| Some(e.ok()?.file_name().to_string_lossy().into_owned()));
    let mut found = vec![];
    for name in names.collect::<Option<Vec<_>>>()?.iter().filter(|n| !n.starts_with('.') && n.to_ascii_lowercase().ends_with(".efi")) {
        let path = format!("{dir}/{name}");
        let file = at(root, &path);
        match version(&file) {
            Some(version) => found.push(version),
            // (one without content is a new one's that has not come yet, and another system's can be anything)
            None if sh::non_empty(&file) && kernel_of(&id, &path).is_some() => return None,
            None => {}
        }
    }
    Some(found)
}

/// The version of the kernel in the main image PATH, when the computer still starts with that as it did, whatever the system at ROOT has
/// become since: it is the one that was put there, its kernel's modules are where a start looks for them, and the firmware takes it. What
/// cannot be told is a no.
pub fn still_starts(root: &str, path: &str) -> Option<String> {
    starts(root, path, is_there(root, path))
}

/// The same, where one that is not in the list, which can have been lost, is taken for the one that was put there when it is whole.
pub fn may_start(root: &str, path: &str) -> bool {
    let unknown = !read(root).contains_key(path) && pe::whole(&at(root, path));
    starts(root, path, unknown || is_there(root, path)).is_some()
}

fn starts(root: &str, path: &str, there: bool) -> Option<String> {
    let file = at(root, path);
    let taken = there && (starts_unsigned(root) || sbctl::signed(root, &file));
    version(&file).filter(|v| taken && kernel_modules::are_there(root, v))
}

/// What a run that was cut short left on the /boot of the system at ROOT, which has the ID, goes: the hidden files of its boot
/// files, those that a preset of somebody's own names among them (a rollback makes them as well), the memory tester and those of
/// the files ALSO, and the ones that have no content yet. The images of KERNELS stay also without content.
pub fn sweep(sound: &Sound, root: &str, id: &str, kernels: &[&str], also: &[String]) -> io::Result<()> {
    let image_of = |file: &str| file.strip_prefix(&format!("{id}-")).and_then(|f| f.strip_suffix(".efi")).map(String::from);
    let ours = |file: &str| image_of(file).as_deref().or_else(|| file.strip_prefix("vmlinuz-")).is_some_and(pkgbase_ok);
    let stays = |file: &str| image_of(file).is_some_and(|base| kernels.contains(&base.as_str()));
    let presets = super::kernels(root).into_iter().filter_map(|(base, _)| Preset::of(root, id, &base).uki);
    let named: Vec<String> = presets.chain([MEMTEST.into()]).collect();
    // (FAT does not tell the case of letters apart)
    let hidden = |file: &str| ours(file) || named.iter().chain(also).any(|path| sh::base(path).eq_ignore_ascii_case(file));
    for dir in ["/boot/EFI/Linux", BOOT, "/boot/memtest86+"].map(|dir| at(root, dir)) {
        let mut left = sound.left(&dir);
        for e in fs::read_dir(&dir).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_file())) {
            let (name, path) = (e.file_name().to_string_lossy().into_owned(), e.path().to_string_lossy().into_owned());
            if staged_for(&name).map_or(ours(&name) && !stays(&name) && !sh::non_empty(&path), hidden) {
                left.push(path);
            }
        }
        for path in left {
            sound.remove(&path, &[])?;
        }
    }
    // (a name that is made again now would be on the disk twice)
    sound.settle()
}
