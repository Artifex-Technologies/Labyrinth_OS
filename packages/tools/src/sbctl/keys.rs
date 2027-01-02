//! sbctl's folder (`DIR`), with the keys that sign what the computer starts, as a btrfs subvolume of its own inside the system (LAB-143).
//! A snapshot leaves out a subvolume that is inside what it is made of: so none has a copy of the signing key, which would stay in it
//! after the keys were changed, and be the one that a rollback signs with. The other side of it is that a system which a rollback makes
//! has no keys. It gets the present system's, before it becomes the system (`carry`).
//!
//! On an install from before that the folder is a plain one, and `own_subvolume` makes a subvolume of it. Snapshots from before keep the
//! copy that they have, until they go.
//!
//! In the time between a rollback and the restart both systems have the keys: a power cut leaves none without them. At the next
//! start `tidy` takes them out of the systems that were set aside, once those of the system itself are whole.
//!
//! In the place of the subvolume a snapshot has an empty folder, which btrfs does not keep on the disk. Something can be renamed over it,
//! but when it changes places with something btrfs finds no entry of it, and takes no write any more until the restart (Linux 7.4; later
//! ones refuse).

use super::{certificate_in, pem};
use crate::boot::{self, at};
use crate::rollback::NEXT;
use crate::sh::{self, Io};
use crate::update_end;
use std::fs;
use std::io;
use std::os::unix::fs::{lchown, MetadataExt, PermissionsExt};
use std::path::Path;

/// The folder: the keys, sbctl's list and the owner's number.
pub const DIR: &str = "/var/lib/sbctl";
/// In it, while the keys are changed (`renewed`): the ones from before, until the firmware has the new ones
pub const OLD: &str = "/var/lib/sbctl/old";
/// The certificate of the new ones in it, where the system had no keys before them
const FIRST: &str = "first.pem";
/// And the new ones while they are made
const NEW: &str = "/var/lib/sbctl/new";
/// The name beside it of the one that is to take its place, and then of the one whose place was taken.
const ASIDE: &str = "/var/lib/sbctl.labyrinth-old";

/// What is done with btrfs: `Real` on the computer, a stand-in in the tests. Its programs follow a link (`own_folders`).
pub trait Btrfs {
    /// Whether P is a subvolume, or a link to one.
    fn is_subvol(&self, p: &str) -> bool;
    /// An empty one made at P, which is not there.
    fn create(&self, p: &str) -> bool;
    /// One made at TO, which is not there, with all that the one at FROM has.
    fn snapshot(&self, from: &str, to: &str) -> bool;
    /// The one at P deleted.
    fn delete(&self, p: &str) -> bool;
    /// What is at A and what is at B, each under the other's name. Neither is an empty folder.
    fn exchange(&self, a: &str, b: &str) -> io::Result<()> {
        sh::rename_exchange(a, b)
    }
    /// The subvolume at P under the name of the empty folder TO, which is gone then.
    fn replace(&self, p: &str, to: &str) -> io::Result<()> {
        fs::rename(p, to)
    }
    /// What was written to the btrfs that holds P flushed to the disk.
    fn flush(&self, p: &str) -> io::Result<()>;
    /// WORK with the folder where the top of the btrfs on DEVICE is mounted meanwhile. Err: why it could not be.
    fn at_top(&self, device: &str, work: &mut dyn FnMut(&str)) -> Result<(), String>;
}

/// The programs of btrfs-progs, in a process group of their own (`sh::run_alone`): a Ctrl+C does not end them midway.
pub struct Real;

impl Btrfs for Real {
    fn is_subvol(&self, p: &str) -> bool {
        sh::run_alone(&["btrfs", "subvolume", "show", p], Io::Null, Io::Null) == 0
    }

    fn create(&self, p: &str) -> bool {
        sh::run_alone(&["btrfs", "subvolume", "create", p], Io::Null, Io::Inherit) == 0
    }

    fn snapshot(&self, from: &str, to: &str) -> bool {
        sh::run_alone(&["btrfs", "subvolume", "snapshot", from, to], Io::Null, Io::Inherit) == 0
    }

    fn delete(&self, p: &str) -> bool {
        sh::run_alone(&["btrfs", "subvolume", "delete", p], Io::Null, Io::Inherit) == 0
    }

    fn flush(&self, p: &str) -> io::Result<()> {
        boot::sync_fs(p)
    }

    fn at_top(&self, device: &str, work: &mut dyn FnMut(&str)) -> Result<(), String> {
        let top = sh::mkdtemp("/run/labyrinth-keys.XXXXXX").map_err(|e| format!("couldn't make a folder in /run: {e}"))?;
        let mount = ["mount", "-t", "btrfs", "-o", "subvolid=5,nosuid,nodev,noexec", "--", device, &top];
        let mounted = sh::run_alone(&mount, Io::Null, Io::Inherit) == 0;
        if mounted {
            work(&top);
        }
        crate::rollback::unmount("", &top);
        mounted.then_some(()).ok_or_else(|| format!("couldn't mount the top of the btrfs on {device}"))
    }
}

// ---- what is in the folder

/// Whether the folder DIR has a signing key.
pub fn there(dir: &str) -> bool {
    sh::non_empty(&format!("{dir}/keys/db/db.key"))
}

/// Whether the folders A and B have the same certificate.
pub fn same_pair(a: &str, b: &str) -> bool {
    certificate_in(a) == certificate_in(b)
}

/// Whether the signing key in the folder DIR is whole and belongs to its certificate: that one names the key's modulus. (A key of another
/// kind than the installer makes, one in the TPM for example, cannot be told to be whole.)
pub fn whole(dir: &str) -> bool {
    let key = fs::read_to_string(format!("{dir}/keys/db/db.key")).ok().and_then(|text| pem(&text, "PRIVATE KEY"));
    match (key.as_deref().and_then(modulus), certificate_in(dir)) {
        (Some(modulus), Some(cert)) => modulus.len() > 128 && cert.windows(modulus.len()).any(|w| w == modulus),
        _ => false,
    }
}

/// The content of the DER value with this TAG that B begins with, and what comes after it.
fn der(b: &[u8], tag: u8) -> Option<(&[u8], &[u8])> {
    let (&[is, short], rest) = b.split_first_chunk::<2>()?;
    let (len, rest) = match usize::from(short) {
        n @ 0..0x80 => (n, rest),
        n => {
            let (len, rest) = rest.split_at_checked(n & 0x7f).filter(|(len, _)| (1..=4).contains(&len.len()))?;
            (len.iter().fold(0, |sum, &b| sum << 8 | usize::from(b)), rest)
        }
    };
    (is == tag).then(|| rest.split_at_checked(len))?
}

/// The modulus of the RSA key in KEY (PKCS#8, as sbctl writes it), as a certificate has it.
fn modulus(key: &[u8]) -> Option<&[u8]> {
    let (number, octets, sequence) = (2, 4, 0x30);
    let (key, _) = der(key, sequence)?;
    let (_version, key) = der(key, number)?;
    let (_kind, key) = der(key, sequence)?;
    let (key, _) = der(key, octets)?;
    let (key, _) = der(key, sequence)?;
    let (_version, key) = der(key, number)?;
    der(key, number).map(|(modulus, _)| modulus)
}

// ---- the folder made, copied and taken away

/// Whether the folders A and B hold the same: the same names, and each file with the same content, mode and owner.
fn same(a: &str, b: &str) -> io::Result<bool> {
    let names = |dir: &str| -> io::Result<Vec<_>> {
        let mut names = fs::read_dir(dir)?.map(|e| Ok(e?.file_name())).collect::<io::Result<Vec<_>>>()?;
        names.sort();
        Ok(names)
    };
    let (in_a, in_b) = (names(a)?, names(b)?);
    if in_a != in_b {
        return Ok(false);
    }
    for name in in_a {
        let of = |dir: &str| Path::new(dir).join(&name).to_string_lossy().into_owned();
        let (a, b) = (of(a), of(b));
        let (of_a, of_b) = (fs::symlink_metadata(&a)?, fs::symlink_metadata(&b)?);
        let what = |m: &fs::Metadata| (m.file_type(), m.mode(), m.uid(), m.gid());
        let content = || if of_a.is_dir() { same(&a, &b) } else { Ok(fs::read(&a)? == fs::read(&b)?) };
        if what(&of_a) != what(&of_b) || !content()? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// All that the folder FROM has copied into the folder TO, with each one's mode and owner, and those of FROM itself. Err: which file could
/// not be, and why.
fn copy(from: &Path, to: &Path) -> Result<(), String> {
    let wrong = |e: io::Error| format!("{}: {e}", from.display());
    let m = fs::symlink_metadata(from).map_err(wrong)?;
    if m.is_dir() {
        if !to.is_dir() {
            fs::create_dir(to).map_err(wrong)?;
        }
        for e in fs::read_dir(from).map_err(wrong)? {
            let name = e.map_err(wrong)?.file_name();
            copy(&from.join(&name), &to.join(&name))?;
        }
    } else if m.is_file() {
        fs::copy(from, to).map_err(wrong)?;
    } else {
        return Err(format!("{} is neither a file nor a folder", from.display()));
    }
    let owned = lchown(to, Some(m.uid()), Some(m.gid()));
    owned.and_then(|()| fs::set_permissions(to, fs::Permissions::from_mode(m.mode() & 0o7777))).map_err(wrong)
}

/// What is at P gone: a subvolume or a folder, or nothing. Err: why it is still there.
fn gone(on: &dyn Btrfs, p: &str) -> Result<(), String> {
    if on.is_subvol(p) {
        // (one ended after its work says that it failed)
        return if on.delete(p) || !sh::exists(p) { Ok(()) } else { Err(format!("couldn't delete {p}")) };
    }
    sh::rm_rf(p).map_err(|e| format!("couldn't remove {p}: {e}"))
}

/// A subvolume made at TO, which is not there, with what the folder FROM has. Err: why not; nothing is there then.
fn made(on: &dyn Btrfs, from: &str, to: &str) -> Result<(), String> {
    let done = match on.is_subvol(from) {
        true => on.snapshot(from, to).then_some(()).ok_or(String::new()),
        false if on.create(to) => copy(Path::new(from), Path::new(to)).map_err(|e| format!(" ({e})")),
        false => Err(String::new()),
    };
    if (done.is_ok() || on.is_subvol(to)) && same(from, to).unwrap_or(false) {
        return Ok(());
    }
    let left = gone(on, to).err().map_or(String::new(), |e| format!(", and {e}"));
    Err(format!("couldn't copy the keys in {from}{}{left}", done.err().unwrap_or_default()))
}

/// What is at ASIDE under the name DIR, and what was there at ASIDE, or gone when nothing was in it. It is on the disk first: after a power
/// cut it would be there without its files.
fn put(on: &dyn Btrfs, aside: &str, dir: &str) -> io::Result<()> {
    on.flush(aside)?;
    let empty = || fs::read_dir(dir).is_ok_and(|mut files| files.next().is_none());
    if !sh::exists(dir) {
        sh::rename_new(aside, dir)
    } else if !on.is_subvol(dir) && empty() {
        on.replace(aside, dir)
    } else {
        on.exchange(dir, aside)
    }
}

/// `DIR` of the system at ROOT is a subvolume of its own afterwards. It is made when it is not there: the keys that come into it later are
/// in no snapshot from their first moment. A plain folder changes places with a subvolume that has the same in it, so that the keys are
/// there at every moment, and is deleted. A link, and what somebody has mounted there, is left alone: no snapshot has what is behind it.
/// Ok: whether that was done now. Err: why not; the plain folder can be there still, under this name or the one beside it.
pub fn own_subvolume(on: &dyn Btrfs, root: &str) -> Result<bool, String> {
    let (dir, aside) = (at(root, DIR), at(root, ASIDE));
    if Path::new(&dir).is_symlink() || mounted(root, DIR) {
        return Ok(false);
    }
    if on.is_subvol(&dir) {
        // (the power went before the plain folder was deleted: every snapshot would have the key that is in it)
        if sh::exists(&aside) && (whole(&dir) || same(&aside, &dir).unwrap_or(false)) {
            gone(on, &aside)?;
        }
        return Ok(false);
    }
    // what a run that was cut short had made so far
    gone(on, &aside)?;
    let wrong = |e: io::Error| format!("{dir}: {e}");
    if !sh::exists(&dir) {
        sh::mkdir_p(&at(root, "/var/lib")).map_err(wrong)?;
        return if on.create(&dir) { Ok(false) } else { Err(format!("couldn't make a subvolume for {dir}")) };
    }
    made(on, &dir, &aside)?;
    if let Err(e) = put(on, &aside, &dir).and_then(|()| on.flush(&dir)).map_err(wrong) {
        if on.is_subvol(&dir) && sh::exists(&aside) {
            let _ = on.exchange(&dir, &aside);
        }
        let _ = gone(on, &aside);
        return Err(e);
    }
    gone(on, &aside)?;
    Ok(true)
}

/// The keys in the folder FROM for the system at ROOT, in place of those that it has there: a copy from before the keys were changed, or
/// what a snapshot holds in the place of a subvolume (an empty folder). Somebody's link stays there, and FROM may be one too. Err: why not;
/// it has what it had then.
pub fn carry(on: &dyn Btrfs, from: &str, root: &str) -> Result<(), String> {
    let (dir, aside) = (at(root, DIR), at(root, ASIDE));
    if Path::new(&dir).is_symlink() || on.is_subvol(&dir) && same(from, &dir).unwrap_or(false) {
        return Ok(());
    }
    gone(on, &aside)?;
    let wrong = |e: io::Error| format!("{dir}: {e}");
    sh::mkdir_p(&at(root, "/var/lib")).map_err(wrong)?;
    let from = fs::canonicalize(from).map_err(|e| format!("{from}: {e}"))?;
    made(on, &from.to_string_lossy(), &aside)?;
    let done = put(on, &aside, &dir).map_err(wrong);
    // (what cannot be deleted now goes with `own_subvolume` at the next start)
    let _ = gone(on, &aside);
    done
}

/// The keys of the system at SYSTEM gone, before that is deleted: btrfs deletes no subvolume with another one in it. Err: why not.
pub fn drop_with(on: &dyn Btrfs, system: &str) -> Result<(), String> {
    own_folders(system).iter().filter(|p| on.is_subvol(p)).try_for_each(|p| gone(on, p))
}

// ---- the keys of the other systems on the same btrfs

/// `DIR` and `ASIDE` of the system at SYSTEM that are there, but none with a link on the way: from the top of the btrfs one leads into the
/// system that runs, whose only keys it can be.
fn own_folders(system: &str) -> Vec<String> {
    let real = fs::canonicalize(system).unwrap_or_default();
    let its = |dir: &&str| fs::canonicalize(at(system, dir)).is_ok_and(|path| path == real.join(&dir[1..]));
    [DIR, ASIDE].into_iter().filter(its).map(|dir| at(system, dir)).collect()
}

/// The systems at TOP, the top of the btrfs, that a rollback or an undo set aside, the newest first.
fn set_aside(top: &str) -> Vec<String> {
    // (their names end with the date)
    let date = |path: &str| sh::base(path).trim_start_matches("@broken-").trim_start_matches("@rolled-back-").to_string();
    let mut found = sh::glob(top, |n| n.starts_with("@broken-") || n.starts_with("@rolled-back-"));
    found.sort_by_key(|path| std::cmp::Reverse(date(path)));
    found
}

/// The folder with the keys that sign what this computer starts: the one of the system @ at TOP, or, when that has none, the one of the
/// system that was set aside last and has keys that are whole.
pub fn find(top: &str) -> Option<String> {
    let own = at(&format!("{top}/@"), DIR);
    if there(&own) {
        return Some(own);
    }
    set_aside(top).iter().flat_map(|system| own_folders(system)).find(|dir| whole(dir))
}

/// Whether something is mounted at the folder POINT in the system at ROOT.
fn mounted(root: &str, point: &str) -> bool {
    let mounts = fs::read_to_string(at(root, "/proc/self/mountinfo")).unwrap_or_default();
    mounts.lines().any(|l| l.split(' ').nth(4) == Some(point))
}

/// `NOT_MOUNTED` when a line of /etc/fstab at ROOT mounts something at `DIR`, or at a folder that this is in, and it is not mounted now:
/// what is in the folder then is not what sbctl has. Where fstab cannot be read, why, when there are no keys and the system had some: they
/// may only not be mounted.
pub fn not_mounted(root: &str) -> Option<String> {
    let holds = |point: &str| point != "/" && Path::new(DIR).starts_with(point);
    let fstab = match boot::fstab(root) {
        Ok(fstab) => fstab,
        Err(why) => {
            let gone = missing(root) && !there(&at(root, DIR));
            return gone.then(|| format!("can't tell whether {DIR} is mounted: {why}"));
        }
    };
    let mut points = boot::fstab_fields(&fstab).filter_map(|f| f.get(1).cloned());
    points.any(|point| holds(&point) && !mounted(root, &point)).then(|| NOT_MOUNTED.into())
}

/// Whether the system at ROOT, which has no keys, had some.
pub fn missing(root: &str) -> bool {
    [SIGNED_WITH, AWAY].iter().any(|p| sh::exists(&at(root, p)))
}

/// Whether the system at ROOT has no keys, and no start will find any: it never had some, or the one that looks for them in the systems
/// that were set aside has (`certificate_note`).
pub fn gone_for_good(root: &str) -> bool {
    let looked = sh::exists(&at(root, AWAY)) || !sh::exists(&at(root, SIGNED_WITH)) || !a_start_looks(root);
    looked && !there(&at(root, DIR)) && not_mounted(root).is_none()
}

/// Whether a start of the system at ROOT looks for lost keys: only one through systemd-boot does, and only a btrfs has other systems in it.
fn a_start_looks(root: &str) -> bool {
    boot::Loader::of(root) == boot::Loader::SystemdBoot && device(root).is_some()
}

/// The device of the btrfs that the system at ROOT runs from. None: it runs from something else.
fn device(root: &str) -> Option<String> {
    let mounts = fs::read_to_string(at(root, "/proc/self/mountinfo")).ok()?;
    // (the last one is on top of the others)
    let of_root = mounts.lines().rfind(|l| l.split(' ').nth(4) == Some("/"))?;
    let mut what = of_root.split_once(" - ")?.1.split(' ');
    (what.next() == Some("btrfs")).then(|| what.next().map(str::to_string))?
}

/// What there is to do for the keys at a start of the system at ROOT, which systemd-boot starts: their folder is a subvolume afterwards,
/// and the systems that were set aside are looked at (`tidy`). The caller has /boot locked, as a rollback has it that gives the next
/// system its keys. The lines to say.
pub fn at_a_start(on: &dyn Btrfs, root: &str) -> Vec<String> {
    let changed = after_a_change(root);
    let Some(device) = device(root) else { return changed };
    if let Some(why) = not_mounted(root).or_else(|| boot::fstab(root).err()) {
        return vec![format!("{why}, so the Secure Boot keys weren't checked")];
    }
    let mut said = changed;
    // (while pacman works its hooks can write there)
    match update_end::alone(root, || own_subvolume(on, root)) {
        Some(Ok(true)) if there(&at(root, DIR)) => said.push("from now on, restore points don't include the Secure Boot keys".to_string()),
        Some(Err(why)) => said.push(format!("restore points still get a copy of the Secure Boot keys: {why}")),
        _ => {}
    }
    if let Err(why) = on.at_top(&device, &mut |top| said.extend(tidy(on, root, top))) {
        said.push(format!("couldn't look for Secure Boot keys in the systems that were set aside: {why}"));
    }
    said
}

/// The same for the installer, in the new system at ROOT before the keys are made: they are in no snapshot from their first moment. What
/// to say.
pub fn at_install(on: &dyn Btrfs, root: &str) -> Option<String> {
    device(root)?;
    own_subvolume(on, root)
        .err()
        .map(|why| format!("each restore point will get a copy of the Secure Boot keys once there are some: {why}"))
}

// ---- other keys in place of the present ones

/// Whether the keys of the system at ROOT were made in place of those in `OLD`, or where there were none: `renewed` leaves them as they are
/// then.
pub fn are_new(root: &str) -> bool {
    let (dir, old) = (at(root, DIR), at(root, OLD));
    whole(&dir) && (are_first(root) || whole(&old) && !same_pair(&old, &dir))
}

/// Whether `renewed` has made the keys of the system at ROOT where there were none, and nobody has seen yet that the firmware has them.
pub fn are_first(root: &str) -> bool {
    let first = fs::read_to_string(at(root, &format!("{OLD}/{FIRST}"))).ok().and_then(|text| pem(&text, "CERTIFICATE"));
    first.is_some() && first == certificate_in(&at(root, DIR))
}

/// Other keys in place of those of the system at ROOT, which are in `OLD` then, or its first ones. MAKE has sbctl make them in the folder
/// that it is given, with the owner's number in the file that it is given: its exit code, and what it said. Ok: whether that was done
/// now, and not by a run that was cut short after it. Err: why not; the keys are the ones from before then.
pub fn renewed(root: &str, make: &dyn Fn(&str, &str) -> (i32, String)) -> Result<bool, String> {
    let (dir, old, new) = (at(root, DIR), at(root, OLD), at(root, NEW));
    // (the old ones are whole there before the new ones take their place)
    if are_new(root) {
        sh::rm_rf(&new).map_err(|e| format!("{NEW}: {e}"))?;
        return Ok(false);
    }
    let (keys, first) = (|dir: &str| format!("{dir}/keys"), !there(&dir));
    for folder in [&old, &new] {
        let made = sh::rm_rf(folder).and_then(|()| sh::mkdir_p_mode(folder, 0o700));
        made.map_err(|e| format!("{folder}: {e}"))?;
    }
    let (code, said) = make(&keys(&new), &format!("{dir}/GUID"));
    if code != 0 || !whole(&new) || same_pair(&new, &dir) {
        return Err(format!("sbctl didn't make new keys (exit code {code}, {})", said.trim()));
    }
    let wrong = |e: io::Error| format!("couldn't put the new keys in place: {e}");
    if first {
        // (before they are in their place: a run after a power cut has to know whose they are)
        let text = fs::read(format!("{new}/keys/db/db.pem")).map_err(wrong)?;
        boot::write_synced(&format!("{old}/{FIRST}"), &text, 0o600).map_err(wrong)?;
        // (what is left there signs nothing)
        boot::sync_fs(&dir).and_then(|()| sh::rm_rf(&keys(&dir))).and_then(|()| fs::rename(keys(&new), keys(&dir))).map_err(wrong)?;
    } else {
        copy(Path::new(&keys(&dir)), Path::new(&keys(&old)))?;
        boot::sync_fs(&dir).and_then(|()| sh::rename_exchange(&keys(&dir), &keys(&new))).map_err(wrong)?;
    }
    boot::sync_fs(&dir).and_then(|()| sh::rm_rf(&new)).map_err(wrong)?;
    Ok(true)
}

/// The certificate of the system at ROOT where every account can read it, as the installer leaves it.
pub fn set_up_with(root: &str) -> Result<(), String> {
    let pem = fs::read(at(root, &format!("{DIR}/keys/db/db.pem"))).map_err(|e| format!("{DIR}/keys/db/db.pem: {e}"))?;
    let file = at(root, SIGNED_WITH);
    let folder = sh::mkdir_p(Path::new(&file).parent().and_then(Path::to_str).unwrap_or_default());
    folder.and_then(|()| boot::write_synced(&file, &pem, 0o644)).map_err(|e| format!("{SIGNED_WITH}: {e}"))?;
    // (the one of keys that were gone)
    sh::rm_f(&at(root, AWAY)).map_err(|e| format!("{AWAY}: {e}"))
}

/// Whether the firmware has the certificate of the system at ROOT, for every account. (Root alone can read the one beside the keys.) None:
/// that cannot be told.
pub fn in_firmware(root: &str) -> Option<bool> {
    let installers = || pem(&fs::read_to_string(at(root, SIGNED_WITH)).ok()?, "CERTIFICATE");
    super::firmware_has(root, &super::certificate(root).or_else(installers)?)
}

/// Whether the keys of the system at ROOT were made in place of others, and the firmware has neither them nor none: some put their maker's
/// keys back.
pub fn not_taken(root: &str) -> bool {
    sh::exists(&at(root, OLD)) && !boot::setup_mode(root) && in_firmware(root) == Some(false)
}

/// Once the firmware has the keys of the system at ROOT: the ones from before them go, and the installer's copy of the certificate is the
/// one of these. (A rollback to a version from before the change brings back the old one, or none.) What to say.
pub fn after_a_change(root: &str) -> Vec<String> {
    let (dir, old) = (at(root, DIR), at(root, OLD));
    if !whole(&dir) || boot::setup_mode(root) || super::enrolled(root) != Some(true) {
        return vec![];
    }
    let mut said = vec![];
    if sh::exists(&old) {
        let first = are_first(root);
        let gone = [&at(root, NEW), &old].into_iter().try_for_each(|folder| sh::rm_rf(folder));
        said.push(match gone {
            Ok(()) if first => "the firmware has the Secure Boot keys".to_string(),
            Ok(()) => "the firmware has the new Secure Boot keys, so the old ones were deleted".to_string(),
            Err(e) => format!("couldn't delete the old Secure Boot keys in {OLD}: {e}"),
        });
    }
    let of_set_up = fs::read_to_string(at(root, SIGNED_WITH)).ok().and_then(|text| pem(&text, "CERTIFICATE"));
    if of_set_up != certificate_in(&dir) {
        said.extend(set_up_with(root).err());
    }
    said
}

/// The top of the btrfs of the system at ROOT is at TOP. When that system's keys are whole, the copies in the systems that a rollback or
/// an undo set aside go, and in a copy that a rollback did not finish: they would be there still after the keys were changed. Not those
/// that are others, unless the firmware knows the system's own: a rollback of an earlier version can have brought old ones back. When it
/// had keys and has none, it gets the ones that such a system has. A subvolume there without keys goes in any case: nobody could delete
/// the system while it is in it. The lines to say.
fn tidy(on: &dyn Btrfs, root: &str, top: &str) -> Vec<String> {
    let (own, mut said) = (at(root, DIR), vec![]);
    let short = |why: String| why.replace(&format!("{top}/"), "");
    let mine = whole(&own);
    for system in set_aside(top).into_iter().chain([format!("{top}/{NEXT}")]) {
        let (name, dirs) = (sh::base(&system), own_folders(&system));
        let copies: Vec<_> = dirs.iter().filter(|dir| there(dir)).collect();
        let others = copies.iter().any(|dir| !same_pair(dir, &own));
        if mine && others && name != NEXT && super::enrolled(root) != Some(true) {
            said.push(format!(
                "{name} keeps its Secure Boot keys: they're different from the system's own, which the firmware might not have"
            ));
            continue;
        }
        let goes = |dir: &&String| on.is_subvol(dir) && (mine || !sh::exists(&format!("{dir}/keys"))) || mine && there(dir);
        match dirs.iter().filter(goes).try_for_each(|dir| gone(on, dir)) {
            Ok(()) if mine && !copies.is_empty() => {
                said.push(format!("removed the copy of the Secure Boot keys from {name}: the system has its own"));
            }
            Ok(()) => {}
            Err(why) => said.push(format!("{name} still has a folder for Secure Boot keys: {}", short(why))),
        }
    }
    if let Some(from) = if there(&own) { None } else { find(top) } {
        let name = from.strip_prefix(&format!("{top}/")).and_then(|p| p.split('/').next()).unwrap_or_default();
        if !missing(root) {
            said.push(format!("{name} has Secure Boot keys, and the system has none: they stay there"));
            return said;
        }
        match carry(on, &from, root) {
            Ok(()) => said.push(format!("the system had no Secure Boot keys, so it got them back from {name}")),
            Err(why) => {
                let why = short(why);
                said.push(format!("the system has no Secure Boot keys, and they couldn't be copied from {name}: {why}. {ONLY_ONES}"));
                return said;
            }
        }
    }
    said.extend(certificate_note(root));
    said
}

/// What is said of a system that was set aside and has the keys, while the system itself has none.
const ONLY_ONES: &str = "Don't delete that system: it has the only ones, and the next start tries again";

/// The certificate that the installer signed the system with. Yggdrasil's Settings go by it: with it Secure Boot is set up.
const SIGNED_WITH: &str = "/var/lib/yggdrasil-install/secure-boot.pem";
/// Its name while the keys to it are gone.
pub const AWAY: &str = "/var/lib/yggdrasil-install/secure-boot.pem.no-keys";

/// The keys are somewhere else than where they should be: that is not to have none.
pub const NOT_MOUNTED: &str = "/var/lib/sbctl isn't mounted, though /etc/fstab names it";

/// What is to be done at ROOT when nothing can be signed.
fn way_out(root: &str) -> String {
    let command = format!("{} labyrinth-boot-keeper new-keys", sh::AS_ROOT);
    let anew = match boot::Loader::of(root) {
        boot::Loader::Grub if boot::setup_mode(root) => return "Only the installer can set up Secure Boot again".into(),
        boot::Loader::Grub => "set up again, which only the installer can do".to_string(),
        // (the old certificate is gone there)
        boot::Loader::SystemdBoot if boot::setup_mode(root) => return format!("To set up Secure Boot again: {command}"),
        // (nobody is to clear the firmware's keys for a system that cannot have any)
        boot::Loader::SystemdBoot => format!("set up again: {command}, which says what to do first"),
    };
    match boot::secure_boot(root) {
        true => format!(
            "Your computer still starts what was signed before. Turn off Secure Boot in the firmware's settings, and leave it off until \
             it's {anew}"
        ),
        false => format!(
            "The firmware might still have the old certificate, and then nothing of this system starts with Secure Boot on. Leave it off \
             until it's {anew}"
        ),
    }
}

/// What has to be known of the keys of the system at ROOT when they are not as they should be. None: they are, or it never had any.
pub fn trouble(root: &str) -> Option<String> {
    let dir = at(root, DIR);
    if let Some(why) = not_mounted(root) {
        return Some(why);
    }
    if there(&dir) {
        // (root alone can read the key, and the self-check is anybody's)
        let hidden = fs::File::open(format!("{dir}/keys/db/db.key")).is_err_and(|e| e.kind() == io::ErrorKind::PermissionDenied);
        let odd = !hidden && !whole(&dir) && !elsewhere(&dir);
        let what = "the keys for Secure Boot are damaged or of an unknown kind, so updates might not be able to sign what they make";
        let away = format!("{} mv {DIR}/keys /root/secure-boot-keys", sh::AS_ROOT);
        return odd.then(|| match boot::Loader::of(root) {
            boot::Loader::Grub => format!("{what}. {}", way_out(root)),
            _ if !a_start_looks(root) => format!("{what}. Move them away first: {away}. {}", way_out(root)),
            _ => format!(
                "{what}. Leave Secure Boot off, move them away ({away}), and restart: your computer then looks for undamaged ones in the \
                 systems that a rollback has set aside. If there are none, `labyrinth-selfcheck` says what to do"
            ),
        });
    }
    if sh::exists(&at(root, AWAY)) || missing(root) && !a_start_looks(root) {
        return Some(format!("the keys for Secure Boot are gone, so nothing can be signed anymore. {}", way_out(root)));
    }
    let not_looked = "the system has no keys for Secure Boot now, so nothing can be signed. The next start looks for them in the systems \
                      that a rollback has set aside: don't delete any of those before you restart";
    sh::exists(&at(root, SIGNED_WITH)).then(|| not_looked.into())
}

/// Whether the signing key in the folder DIR is one that sbctl keeps in the TPM or on a security key: the file only says where, and cannot
/// be told to be whole.
pub fn elsewhere(dir: &str) -> bool {
    let key = fs::read_to_string(format!("{dir}/keys/db/db.key")).unwrap_or_default();
    let begins = |with: &str| key.trim_start().starts_with(with);
    (begins("{") || begins("-----BEGIN TSS2 ")) && certificate_in(dir).is_some()
}

/// The certificate `SIGNED_WITH` of the system at ROOT gets the name `AWAY` when there are no keys, and its own again when there are some
/// that belong to it. What to say then.
fn certificate_note(root: &str) -> Option<String> {
    let (dir, set_up, away) = (at(root, DIR), at(root, SIGNED_WITH), at(root, AWAY));
    let renamed = |from: &str, to: &str| fs::rename(from, to).err().map(|e| format!("couldn't rename {from}: {e}"));
    if !there(&dir) {
        return sh::exists(&set_up).then(|| renamed(&set_up, &away).or_else(|| trouble(root)))?;
    }
    let of_away = fs::read_to_string(&away).ok().and_then(|text| pem(&text, "CERTIFICATE"));
    let back = of_away.is_some() && of_away == certificate_in(&dir) && whole(&dir) && !sh::exists(&set_up);
    back.then(|| renamed(&away, &set_up).unwrap_or_else(|| "the keys for Secure Boot are back, so it's set up again".into()))
}

/// The entries of sbctl's list (the text of files.json) with a file on /boot or /efi, to be read or to be written, by the names that
/// `sbctl remove-file` takes. These partitions are not encrypted, and every other system on the computer can write there, but sbctl
/// signs what lies there at each update of a kernel.
pub fn outside(json: &str) -> Vec<String> {
    let Ok(serde_json::Value::Object(list)) = serde_json::from_str(json) else { return vec![] };
    let is = |path: &str| ["/boot/", "/efi/"].iter().any(|dir| path.starts_with(dir));
    let names = |entry: &serde_json::Value| ["file", "output_file"].iter().any(|n| entry.get(n).and_then(|f| f.as_str()).is_some_and(is));
    let mut found: Vec<String> = list.iter().filter(|(key, entry)| is(key) || names(entry)).map(|(key, _)| key.clone()).collect();
    found.sort();
    found
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use std::cell::{Cell, RefCell};
    use std::collections::BTreeSet;

    /// Folders for subvolumes: which ones are some is known by their inodes.
    #[derive(Default)]
    pub struct Folders {
        are: RefCell<BTreeSet<u64>>,
        /// what was done, by its first word
        pub log: RefCell<Vec<&'static str>>,
        /// the step, by its number, that fails; and whether all after it do too (the power is gone)
        pub fails: Cell<Option<usize>>,
        pub ends: Cell<bool>,
        /// the step that fails has done its work before
        pub late: Cell<bool>,
        /// what is made lacks a file
        pub spoils: Cell<bool>,
        /// the folder for the top of the btrfs
        pub top: RefCell<String>,
    }

    impl Folders {
        fn inode(p: &str) -> Option<u64> {
            fs::symlink_metadata(p).ok().map(|m| m.ino())
        }

        /// The folder P is a subvolume.
        pub fn is_one(&self, p: &str) {
            self.are.borrow_mut().insert(Self::inode(p).unwrap());
        }

        fn step(&self, what: &'static str) -> bool {
            let n = self.log.borrow().len();
            self.log.borrow_mut().push(what);
            !self.fails.get().is_some_and(|fails| n == fails || self.ends.get() && n > fails)
        }

        fn steps(&self, how: &str, work: impl FnOnce() -> io::Result<()>, what: &'static str) -> io::Result<()> {
            if self.step(what) {
                work()
            } else {
                Err(io::Error::other(how.to_string()))
            }
        }
    }

    impl Btrfs for Folders {
        fn is_subvol(&self, p: &str) -> bool {
            fs::metadata(p).is_ok_and(|m| self.are.borrow().contains(&m.ino()))
        }

        fn create(&self, p: &str) -> bool {
            assert!(!sh::exists(p), "{p}");
            let made = self.step("create") && fs::create_dir(p).is_ok();
            if made {
                self.is_one(p);
            }
            made
        }

        fn snapshot(&self, from: &str, to: &str) -> bool {
            assert!(self.is_subvol(from) && !sh::exists(to), "{from} {to}: btrfs would put it into the folder that is there");
            let well = self.step("snapshot");
            let made = (well || self.late.get()) && copy(Path::new(from), Path::new(to)).is_ok();
            if made {
                self.is_one(to);
            }
            if self.spoils.get() {
                fs::remove_file(format!("{to}/GUID")).unwrap();
            }
            made && well
        }

        fn delete(&self, p: &str) -> bool {
            // (btrfs-progs goes where a link leads)
            let p = fs::canonicalize(p).unwrap().to_str().unwrap().to_string();
            assert!(self.is_subvol(&p), "{p}");
            let inode = Self::inode(&p).unwrap();
            let well = self.step("delete");
            let gone = (well || self.late.get()) && fs::remove_dir_all(&p).is_ok();
            if gone {
                self.are.borrow_mut().remove(&inode);
            }
            gone && well
        }

        fn exchange(&self, a: &str, b: &str) -> io::Result<()> {
            // (a snapshot has an empty folder in the place of a subvolume: Linux 7.4 ends all writing when that one is exchanged)
            for p in [a, b] {
                assert!(self.is_subvol(p) || fs::read_dir(p).unwrap().next().is_some(), "{p} is empty");
            }
            self.steps("no exchange", || sh::rename_exchange(a, b), "exchange")
        }

        fn replace(&self, p: &str, to: &str) -> io::Result<()> {
            assert!(!self.is_subvol(to), "{to}: btrfs puts nothing instead of a subvolume");
            self.steps("no replacing", || fs::rename(p, to), "replace")
        }

        fn flush(&self, p: &str) -> io::Result<()> {
            assert!(sh::exists(p), "{p}");
            self.steps("no flush", || Ok(()), "flush")
        }

        fn at_top(&self, device: &str, work: &mut dyn FnMut(&str)) -> Result<(), String> {
            let look = || {
                work(&self.top.borrow());
                Ok(())
            };
            self.steps("no top", look, "top").map_err(|e| format!("{device}: {e}"))
        }
    }

    fn value(tag: u8, content: &[u8]) -> Vec<u8> {
        let len = content.len() as u32;
        let size = match len {
            0..0x80 => vec![len as u8],
            _ => [&[0x84][..], &len.to_be_bytes()].concat(),
        };
        [&[tag][..], &size, content].concat()
    }

    fn text(what: &str, der: &[u8]) -> String {
        let lines: Vec<String> = crate::agent_rec::b64(der).as_bytes().chunks(64).map(|l| String::from_utf8(l.to_vec()).unwrap()).collect();
        format!("-----BEGIN {what}-----\n{}\n-----END {what}-----\n", lines.join("\n"))
    }

    /// A key as sbctl writes one, and its certificate: N tells one pair from another.
    pub fn pair(n: u8) -> (String, Vec<u8>) {
        let modulus = [&[0][..], &(0..=255).map(|i: u8| i ^ n).collect::<Vec<_>>()].concat();
        let rsa = [value(2, &[0]), value(2, &modulus), value(2, &[1, 0, 1]), value(2, &[9; 300])].concat();
        let key = value(0x30, &[value(2, &[0]), value(0x30, b"rsa"), value(4, &value(0x30, &rsa))].concat());
        (text("PRIVATE KEY", &key), value(0x30, &[&b"issued to me "[..], &value(2, &modulus), b" signed"].concat()))
    }

    /// What the PEM file with this TEXT has.
    fn pem_of(text: &str) -> Vec<u8> {
        pem(text, "PRIVATE KEY").unwrap()
    }

    /// sbctl's folder DIR with the pair N.
    pub fn keys_in(dir: &str, n: u8) {
        let (key, cert) = pair(n);
        for (file, content) in [
            ("keys/db/db.key", key.clone()),
            ("keys/db/db.pem", text("CERTIFICATE", &cert)),
            ("keys/PK/PK.key", key),
            ("GUID", format!("guid {n}")),
            ("files.json", "{}".into()),
        ] {
            let path = Path::new(dir).join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let _ = fs::remove_file(&path);
            fs::write(&path, content).unwrap();
            let mode = if file.ends_with(".key") { 0o400 } else { 0o644 };
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        }
    }

    /// Which pair the folder DIR has.
    pub fn number(dir: &str) -> Option<u8> {
        fs::read_to_string(format!("{dir}/GUID")).ok()?.strip_prefix("guid ")?.parse().ok()
    }

    #[test]
    fn a_key_is_whole_with_the_certificate_that_names_it() {
        let t = TempDir::new();
        let dir = t.p("sbctl");
        assert!(!whole(&dir) && !there(&dir));
        keys_in(&dir, 1);
        assert!(whole(&dir) && there(&dir));
        let (key, pem) = (format!("{dir}/keys/db/db.key"), format!("{dir}/keys/db/db.pem"));
        let put = |path: &str, content: &str| {
            fs::remove_file(path).unwrap();
            fs::write(path, content).unwrap();
        };
        let (mine, _) = pair(1);
        for wrong in [
            String::new(),
            mine[..mine.len() / 2].to_string(),
            // (its end is there, and some of it is not)
            mine.lines().enumerate().filter(|(i, _)| *i != 5).map(|(_, l)| format!("{l}\n")).collect(),
            mine.replace("PRIVATE KEY", "TSS2 PRIVATE KEY"),
            text("PRIVATE KEY", &value(0x30, &[value(2, &[0]), value(0x30, b"ec"), value(4, &value(0x30, &value(2, &[1])))].concat())),
            text("PRIVATE KEY", &[0x30, 0x89, 1, 2, 3, 4, 5, 6, 7, 8, 9]),
            text("PRIVATE KEY", &[0x30]),
            text("PRIVATE KEY", &[&[0x31], &pem_of(&mine)[1..]].concat()),
            pair(2).0,
        ] {
            put(&key, &wrong);
            assert!(!whole(&dir), "{wrong}");
            assert_eq!(there(&dir), !wrong.is_empty());
        }
        put(&key, &mine);
        assert!(whole(&dir));
        put(&pem, "");
        assert!(!whole(&dir));
        // (nobody makes one that small, and a few bytes are found in any certificate)
        let rsa = [value(2, &[0]), value(2, &[7; 128])].concat();
        let small = value(0x30, &[value(2, &[0]), value(0x30, b"rsa"), value(4, &value(0x30, &rsa))].concat());
        put(&key, &text("PRIVATE KEY", &small));
        put(&pem, &text("CERTIFICATE", &[7; 200]));
        assert!(modulus(&small) == Some(&[7; 128]) && !whole(&dir));
        assert_eq!(der(&[&[0x30, 0x80][..], &[1; 200]].concat(), 0x30), None, "a value without a length");
    }

    #[test]
    fn a_copy_is_whole_or_it_is_none() {
        let (t, on) = (TempDir::new(), Folders::default());
        let (from, to) = (t.p("a"), t.p("b"));
        keys_in(&from, 1);
        // what cannot be copied is named
        let link = format!("{from}/keys/link");
        std::os::unix::fs::symlink("db", &link).unwrap();
        let why = format!("couldn't copy the keys in {from} ({link} is neither a file nor a folder)");
        assert_eq!((made(&on, &from, &to), sh::exists(&to)), (Err(why), false));
        fs::remove_file(&link).unwrap();
        // the program says that all went well, and a file is not there
        on.is_one(&from);
        on.spoils.set(true);
        let why = format!("couldn't copy the keys in {from}");
        assert_eq!((made(&on, &from, &to), sh::exists(&to)), (Err(why.clone()), false));
        on.log.take();
        on.fails.set(Some(1));
        assert_eq!(made(&on, &from, &to), Err(format!("{why}, and couldn't delete {to}")));
        // it was ended after its work, and says that it failed
        on.spoils.set(false);
        on.late.set(true);
        on.log.take();
        on.fails.set(Some(0));
        assert_eq!((gone(&on, &to), sh::exists(&to)), (Ok(()), false));
        on.log.take();
        assert_eq!(made(&on, &from, &to), Ok(()));
        assert!(on.is_subvol(&to) && same(&from, &to).unwrap());
    }

    /// Whoever may read a key by its group may do so in the copy, and nobody else.
    #[test]
    fn a_copy_has_the_owners_too() {
        let status = fs::read_to_string("/proc/self/status").unwrap();
        let ids = |name: &str| -> Vec<u32> {
            let line = status.lines().find_map(|l| l.strip_prefix(name)).unwrap_or_default();
            line.split_whitespace().filter_map(|w| w.parse().ok()).collect()
        };
        // (root can give a file to any group, everybody else only to one of his own)
        let own = ids("Gid:")[1];
        let other = if ids("Uid:")[1] == 0 { Some(1) } else { ids("Groups:").into_iter().find(|g| *g != own) };
        let Some(other) = other else { return };
        let t = TempDir::new();
        keys_in(&t.p("a"), 1);
        let key = t.p("a/keys/db/db.key");
        // (a group that is not known in a container cannot be given)
        if lchown(&key, None, Some(other)).is_ok() {
            copy(Path::new(&t.p("a")), Path::new(&t.p("b"))).unwrap();
            assert_eq!(fs::metadata(t.p("b/keys/db/db.key")).unwrap().gid(), other);
        }
    }

    #[test]
    fn keys_that_are_damaged_are_a_trouble_and_ones_that_are_elsewhere_are_none() {
        let t = TempDir::new();
        let root = t.p("");
        let dir = at(&root, DIR);
        assert_eq!(trouble(&root), None);
        let put = |file: &str, content: &str| {
            keys_in(&dir, 1);
            let file = format!("{dir}/keys/db/{file}");
            fs::remove_file(&file).unwrap();
            fs::write(&file, content).unwrap();
            trouble(&root)
        };
        let (key, _) = pair(1);
        for (file, content) in [("db.key", &key[..key.len() / 2]), ("db.key", "nothing"), ("db.pem", ""), ("db.pem", "half")] {
            let why = put(file, content).unwrap();
            assert!(why.starts_with("the keys for Secure Boot are damaged or of an unknown kind"), "{file}: {why}");
        }
        // (in the TPM, and on a security key)
        let tpm = key.replace("PRIVATE KEY", "TSS2 PRIVATE KEY");
        for content in [&key, &tpm, r#"{"Serial": 1}"#] {
            assert_eq!(put("db.key", content), None, "{content}");
        }
        fs::write(format!("{dir}/keys/db/db.pem"), "").unwrap();
        assert!(trouble(&root).is_some(), "nobody can tell what those sign");
    }

    #[test]
    fn the_folder_becomes_a_subvolume_with_the_same_in_it() {
        let (t, on) = (TempDir::new(), Folders::default());
        let (root, dir) = (t.p(""), t.p("var/lib/sbctl"));
        // there is none yet: a subvolume, so that the keys are in no snapshot from their first moment
        assert_eq!(own_subvolume(&on, &root), Ok(false));
        assert!(on.is_subvol(&dir) && fs::read_dir(&dir).unwrap().next().is_none());
        assert!(on.delete(&dir));
        keys_in(&dir, 1);
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o750)).unwrap();
        let before = t.p("before");
        copy(Path::new(&dir), Path::new(&before)).unwrap();
        on.log.borrow_mut().clear();
        assert_eq!(own_subvolume(&on, &root), Ok(true));
        assert!(on.is_subvol(&dir) && same(&before, &dir).unwrap() && !sh::exists(&t.p("var/lib/sbctl.labyrinth-old")));
        assert_eq!(fs::metadata(&dir).unwrap().mode() & 0o777, 0o750);
        assert_eq!(*on.log.borrow(), ["create", "flush", "exchange", "flush"], "on the disk before it gets the name");
        assert_eq!(own_subvolume(&on, &root), Ok(false));
        assert_eq!(on.log.borrow().len(), 4, "nothing more is done");
        // an empty one: a snapshot has it in the place of the subvolume, and it never changes places with one
        assert!(on.delete(&dir));
        fs::create_dir(&dir).unwrap();
        on.log.borrow_mut().clear();
        assert_eq!(own_subvolume(&on, &root), Ok(true));
        assert_eq!(*on.log.borrow(), ["create", "flush", "replace", "flush"]);
        assert!(on.is_subvol(&dir) && !sh::exists(&t.p("var/lib/sbctl.labyrinth-old")));
        // a step that fails leaves it, and nothing beside it
        for n in 0..3 {
            on.fails.set(None);
            assert!(on.delete(&dir));
            fs::create_dir(&dir).unwrap();
            on.log.borrow_mut().clear();
            on.fails.set(Some(n));
            assert!(own_subvolume(&on, &root).is_err(), "{n}");
            assert!(sh::is_dir(&dir) && !on.is_subvol(&dir) && !sh::exists(&t.p("var/lib/sbctl.labyrinth-old")), "{n}");
            on.fails.set(None);
            assert_eq!(own_subvolume(&on, &root), Ok(true));
        }
    }

    /// The keys are behind a link, or on something that is mounted there: they are in no snapshot, and stay where they are.
    #[test]
    fn what_somebody_keeps_elsewhere_is_left_alone() {
        let (t, on) = (TempDir::new(), Folders::default());
        on.top.replace(t.p(""));
        let kept = "@broken-2026-12-01-100000";
        let (root, own) = (t.p("@"), t.p("@/srv/keys"));
        keys_in(&own, 1);
        for system in ["@", kept, NEXT] {
            fs::create_dir_all(t.p(&format!("{system}/var/lib"))).unwrap();
            // (from the top of the btrfs it leads into the system that runs)
            std::os::unix::fs::symlink(&own, t.p(&format!("{system}/var/lib/sbctl"))).unwrap();
        }
        running(&root, [""; 2]);
        for subvolume in [false, true] {
            if subvolume {
                on.is_one(&own);
            }
            assert_eq!(at_a_start(&on, &root), [""; 0]);
            assert_eq!(drop_with(&on, &t.p(NEXT)), Ok(()));
            assert_eq!(carry(&on, &at(&root, DIR), &t.p(NEXT)), Ok(()));
            assert_eq!(on.log.take(), ["top"], "{subvolume}");
            assert!(whole(&own) && whole(&at(&root, DIR)) && fs::symlink_metadata(at(&t.p(NEXT), DIR)).unwrap().is_symlink());
        }
        // a link on the way there as well
        let above = "@broken-2026-12-02-100000";
        fs::create_dir_all(t.p(&format!("{above}/var"))).unwrap();
        std::os::unix::fs::symlink(t.p("@/var/lib"), t.p(&format!("{above}/var/lib"))).unwrap();
        assert!(at_a_start(&on, &root).is_empty() && whole(&at(&root, DIR)));
        fs::remove_file(at(&root, DIR)).unwrap();
        assert_eq!(find(&t.p("")), None, "they are not that system's");
        // the snapshot's own folder leads the next system to the same keys
        fs::rename(&own, at(&root, DIR)).unwrap();
        fs::remove_file(at(&t.p(NEXT), DIR)).unwrap();
        assert_eq!(carry(&on, &at(&root, DIR), &t.p(NEXT)), Ok(()));
        assert!(on.is_subvol(&at(&t.p(NEXT), DIR)) && whole(&at(&t.p(NEXT), DIR)));
        // something mounted there: another file system cannot change places, and a snapshot does not have it
        let t = TempDir::new();
        let (on, root, [own, _]) = two_systems(&t, None, None, None);
        assert!(on.delete(&own));
        keys_in(&own, 1);
        on.log.take();
        running(&root, ["33 29 8:3 / /var/lib/sbctl rw - ext4 /dev/w rw\n", ""]);
        assert_eq!((at_a_start(&on, &root), on.log.take()), (vec![], vec!["top", "delete"]), "the empty one that was set aside goes");
        assert!(whole(&own) && !on.is_subvol(&own));
    }

    /// The installer makes the keys after it: the folder is a subvolume by then, or a line says that it is none.
    #[test]
    fn an_install_has_the_folder_as_a_subvolume_before_there_are_keys() {
        let mounts = |t: &TempDir, what: &str| {
            fs::create_dir_all(t.p("proc/self")).unwrap();
            fs::write(t.p("proc/self/mountinfo"), format!("29 1 0:29 /@ / rw shared:1 - {what} /dev/vda2 rw\n")).unwrap();
        };
        // (sbctl's own hook has made it already, with its empty lists)
        for there in [false, true] {
            let (t, on) = (TempDir::new(), Folders::default());
            let dir = t.p("var/lib/sbctl");
            if there {
                fs::create_dir_all(&dir).unwrap();
                fs::write(format!("{dir}/files.json"), "{}").unwrap();
            }
            mounts(&t, "ext4");
            assert_eq!((at_install(&on, &t.p("")), on.log.borrow().len(), sh::exists(&dir)), (None, 0, there));
            mounts(&t, "btrfs");
            on.fails.set(Some(0));
            let why = at_install(&on, &t.p("")).unwrap();
            assert!(why.starts_with("each restore point will get a copy of the Secure Boot keys once there are some: "), "{why}");
            assert!(!on.is_subvol(&dir) && sh::exists(&dir) == there);
            on.fails.set(None);
            assert_eq!((at_install(&on, &t.p("")), on.is_subvol(&dir)), (None, true));
            assert_eq!(fs::read(format!("{dir}/files.json")).is_ok_and(|b| b == b"{}"), there);
        }
    }

    #[test]
    fn two_folders_are_the_same_down_to_each_file() {
        let t = TempDir::new();
        let (a, b) = (t.p("a"), t.p("b"));
        keys_in(&a, 1);
        let again = || {
            let _ = fs::remove_dir_all(&b);
            copy(Path::new(&a), Path::new(&b)).unwrap();
            assert!(same(&a, &b).unwrap());
        };
        for change in [
            &|| fs::write(format!("{b}/GUID"), "guid 2").unwrap(),
            &|| fs::write(format!("{b}/more"), "").unwrap(),
            &|| fs::remove_file(format!("{b}/keys/PK/PK.key")).unwrap(),
            &|| fs::set_permissions(format!("{b}/keys/db/db.key"), fs::Permissions::from_mode(0o444)).unwrap(),
            &|| {
                fs::remove_file(format!("{b}/GUID")).unwrap();
                fs::create_dir(format!("{b}/GUID")).unwrap();
            },
        ] as [&dyn Fn(); 5]
        {
            again();
            change();
            assert!(!same(&a, &b).unwrap());
        }
        // what is no file is not copied: such a folder stays as it is
        std::os::unix::fs::symlink("GUID", format!("{a}/link")).unwrap();
        assert!(copy(Path::new(&a), Path::new(&t.p("c"))).is_err());
    }

    /// WORK with each of its steps failing in turn, alone and with all that come after it; AFTER is told which one, and looks.
    fn each_step(
        prepare: &dyn Fn(&TempDir, &Folders),
        work: &dyn Fn(&TempDir, &Folders) -> bool,
        after: &dyn Fn(&TempDir, &Folders, bool, &str),
    ) {
        for ends in [false, true] {
            for n in 0.. {
                let (t, on) = (TempDir::new(), Folders::default());
                prepare(&t, &on);
                on.log.borrow_mut().clear();
                on.fails.set(Some(n));
                on.ends.set(ends);
                let done = work(&t, &on);
                let steps = on.log.borrow().len();
                on.fails.set(None);
                if steps <= n {
                    assert!(done && n > 3, "{n}");
                    break;
                }
                after(&t, &on, done, &format!("step {n} of {:?}, ends: {ends}", on.log.borrow()));
            }
        }
    }

    #[test]
    fn whenever_the_change_stops_the_keys_are_there_and_the_next_run_ends_it() {
        let (dir, aside) = ("var/lib/sbctl", "var/lib/sbctl.labyrinth-old");
        let prepare = |t: &TempDir, _: &Folders| keys_in(&t.p(dir), 1);
        let work = |t: &TempDir, on: &Folders| own_subvolume(on, &t.p("")).is_ok();
        each_step(&prepare, &work, &|t, on, done, at| {
            assert!(!done && whole(&t.p(dir)), "{at}");
            if !on.ends.get() {
                assert!(!sh::exists(&t.p(aside)) || on.is_subvol(&t.p(aside)), "{at}: the key's old copy stays");
                assert!(!on.is_subvol(&t.p(dir)), "{at}: the one that is surely on the disk has the name");
            }
            assert!(own_subvolume(on, &t.p("")).is_ok(), "{at}");
            assert!(on.is_subvol(&t.p(dir)) && whole(&t.p(dir)) && !sh::exists(&t.p(aside)), "{at}");
        });
        // the power went before the plain folder was deleted; keys that cannot be told to be whole are the same in both
        for file in ["", "keys/db/db.pem"] {
            let (t, on) = (TempDir::new(), Folders::default());
            for name in [dir, aside] {
                keys_in(&t.p(name), 1);
                let _ = fs::remove_file(t.p(&format!("{name}/{file}")));
            }
            on.is_one(&t.p(dir));
            assert_eq!((own_subvolume(&on, &t.p("")), sh::exists(&t.p(aside))), (Ok(false), false), "{file}");
            assert_eq!(number(&t.p(dir)), Some(1));
        }
        // the plain folder is still there, and the keys in the subvolume are not whole: it may have the only ones
        let (t, on) = (TempDir::new(), Folders::default());
        for (name, n) in [(dir, 1), (aside, 2)] {
            keys_in(&t.p(name), n);
        }
        on.is_one(&t.p(dir));
        fs::remove_file(t.p("var/lib/sbctl/keys/db/db.pem")).unwrap();
        assert_eq!(own_subvolume(&on, &t.p("")), Ok(false));
        assert_eq!(number(&t.p(aside)), Some(2));
    }

    #[test]
    fn the_next_system_gets_the_keys_in_place_of_its_own() {
        let (dir, aside) = ("next/var/lib/sbctl", "next/var/lib/sbctl.labyrinth-old");
        type Prepare<'a> = &'a dyn Fn(&TempDir, &Folders);
        let has: [(&str, Prepare); 8] = [
            ("nothing", &|_, _| {}),
            ("the same in a plain folder", &|t, _| keys_in(&t.p(dir), 1)),
            ("an empty folder", &|t, _| fs::create_dir_all(t.p(dir)).unwrap()),
            ("a plain folder", &|t, _| keys_in(&t.p(dir), 2)),
            ("sbctl's folder without keys", &|t, _| {
                fs::create_dir_all(t.p(dir)).unwrap();
                fs::write(t.p(&format!("{dir}/files.json")), "{}").unwrap();
            }),
            ("an empty subvolume", &|t, on| {
                fs::create_dir_all(t.p(dir)).unwrap();
                on.is_one(&t.p(dir));
            }),
            ("a subvolume", &|t, on| {
                keys_in(&t.p(dir), 2);
                on.is_one(&t.p(dir));
            }),
            ("what is left of a run before", &|t, on| {
                keys_in(&t.p(dir), 2);
                keys_in(&t.p(aside), 3);
                on.is_one(&t.p(aside));
            }),
        ];
        for plain in [false, true] {
            for (what, has) in &has {
                let prepare = |t: &TempDir, on: &Folders| {
                    keys_in(&t.p("own"), 1);
                    if !plain {
                        on.is_one(&t.p("own"));
                    }
                    has(t, on);
                };
                let (t, on) = (TempDir::new(), Folders::default());
                prepare(&t, &on);
                assert_eq!(carry(&on, &t.p("own"), &t.p("next")), Ok(()), "{what}");
                assert!(on.is_subvol(&t.p(dir)) && number(&t.p(dir)) == Some(1) && whole(&t.p(dir)), "{what}");
                assert!(!sh::exists(&t.p(aside)) && whole(&t.p("own")), "{what}");
                // (it was on the disk before it had its name)
                let made = if plain { "create" } else { "snapshot" };
                let log: Vec<_> = on.log.borrow().iter().copied().skip_while(|step| *step != made).collect();
                assert!(log.starts_with(&[made, "flush"]) && !log[2..].contains(&"flush"), "{what}: {log:?}");
                // (nothing to do any more)
                on.log.borrow_mut().clear();
                assert_eq!(carry(&on, &t.p("own"), &t.p("next")), Ok(()));
                assert!(on.log.borrow().is_empty(), "{what}");
                // a copy that cannot be made: it has what it had
                let (t, on) = (TempDir::new(), Folders::default());
                prepare(&t, &on);
                let had = number(&t.p(dir));
                let first = if *what == "what is left of a run before" { 1 } else { 0 };
                on.fails.set(Some(first));
                let why = carry(&on, &t.p("own"), &t.p("next")).unwrap_err();
                assert_eq!(why, format!("couldn't copy the keys in {}", t.p("own")), "{what}");
                assert_eq!((number(&t.p(dir)), whole(&t.p("own"))), (had, true), "{what}");
                // whichever step fails, it has what it had, or all of the new ones; and the next run ends it
                for ends in [false, true] {
                    for n in 0.. {
                        let (t, on) = (TempDir::new(), Folders::default());
                        prepare(&t, &on);
                        on.log.borrow_mut().clear();
                        on.fails.set(Some(n));
                        on.ends.set(ends);
                        let done = carry(&on, &t.p("own"), &t.p("next"));
                        let at = format!("{what}, step {n} of {:?}, ends: {ends}", on.log.borrow());
                        if on.log.borrow().len() <= n {
                            assert!(done.is_ok() && n > 1, "{at}");
                            break;
                        }
                        on.fails.set(None);
                        let new = number(&t.p(dir)) == Some(1) && whole(&t.p(dir));
                        assert!(if done.is_ok() { new } else { number(&t.p(dir)) == had }, "{at}");
                        assert_eq!(carry(&on, &t.p("own"), &t.p("next")), Ok(()), "{at}");
                        assert!(on.is_subvol(&t.p(dir)) && number(&t.p(dir)) == Some(1) && whole(&t.p("own")), "{at}");
                    }
                }
            }
        }
    }

    #[test]
    fn only_the_subvolumes_have_to_go_before_a_system_is_deleted() {
        let (t, on) = (TempDir::new(), Folders::default());
        let [dir, aside] = [DIR, ASIDE].map(|dir| at(&t.p("kept"), dir));
        for (subvolume, plain) in [(&dir, &aside), (&aside, &dir)] {
            keys_in(subvolume, 1);
            keys_in(plain, 2);
            on.is_one(subvolume);
            assert_eq!(drop_with(&on, &t.p("kept")), Ok(()));
            assert_eq!([subvolume, plain].map(|dir| sh::exists(dir)), [false, true]);
        }
    }

    #[test]
    fn the_keys_are_the_system_s_own_or_those_of_the_one_set_aside_last() {
        let t = TempDir::new();
        let top = t.p("");
        let of = |system: &str| t.p(&format!("{system}/var/lib/sbctl"));
        assert_eq!(find(&top), None);
        fs::create_dir_all(of("@")).unwrap();
        keys_in(&of("@broken-2026-12-01-100000"), 1);
        keys_in(&of("@rolled-back-2026-12-03-100000"), 3);
        keys_in(&of("@broken-2026-12-02-100000"), 2);
        keys_in(&of(NEXT), 4);
        keys_in(&of("@home"), 5);
        let found = || find(&top).and_then(|dir| number(&dir));
        assert_eq!(found(), Some(3));
        keys_in(&of("@broken-2026-12-04-100000"), 7);
        assert_eq!(found(), Some(7), "the date counts, and not how it was set aside");
        fs::remove_dir_all(t.p("@broken-2026-12-04-100000")).unwrap();
        fs::remove_file(format!("{}/keys/db/db.pem", of("@rolled-back-2026-12-03-100000"))).unwrap();
        assert_eq!(found(), Some(2), "that one isn't complete");
        fs::rename(of("@broken-2026-12-02-100000"), format!("{}.labyrinth-old", of("@broken-2026-12-02-100000"))).unwrap();
        assert_eq!(found(), Some(2), "a run was cut short in it");
        for system in ["@broken-2026-12-01-100000", "@broken-2026-12-02-100000"] {
            fs::remove_dir_all(t.p(system)).unwrap();
        }
        assert_eq!(found(), None, "the copy that a rollback did not finish has them from another one");
        keys_in(&of("@"), 6);
        assert_eq!(found(), Some(6));
        // (sbctl can have a key of another kind, and it is the system's)
        fs::remove_file(format!("{}/keys/db/db.pem", of("@"))).unwrap();
        assert_eq!(found(), Some(6));
    }

    /// The top of a btrfs with the system @ and one that was set aside, and the certificate that the installer signed with.
    fn two_systems(t: &TempDir, own: Option<u8>, kept: Option<u8>, signed_with: Option<u8>) -> (Folders, String, [String; 2]) {
        let on = Folders::default();
        on.top.replace(t.p(""));
        let dirs = ["@", "@broken-2026-12-01-100000"].map(|system| t.p(&format!("{system}/var/lib/sbctl")));
        for (dir, n) in dirs.iter().zip([own, kept]) {
            fs::create_dir_all(dir).unwrap();
            on.is_one(dir);
            if let Some(n) = n {
                keys_in(dir, n);
            }
        }
        let root = t.p("@");
        fs::create_dir_all(at(&root, "/var/lib/yggdrasil-install")).unwrap();
        if let Some(n) = signed_with {
            fs::write(at(&root, SIGNED_WITH), text("CERTIFICATE", &pair(n).1)).unwrap();
        }
        (on, root, dirs)
    }

    #[test]
    fn a_start_takes_the_copies_away_once_the_system_has_its_own() {
        let t = TempDir::new();
        let (on, root, [own, kept]) = two_systems(&t, Some(1), Some(1), Some(1));
        let gone = "removed the copy of the Secure Boot keys from @broken-2026-12-01-100000: the system has its own";
        assert_eq!(tidy(&on, &root, &t.p("")), [gone]);
        assert!(whole(&own) && !sh::exists(&kept) && sh::exists(&at(&root, SIGNED_WITH)));
        assert_eq!(tidy(&on, &root, &t.p("")), [""; 0], "nothing is left to do or to say");
        // a plain folder of an earlier install as well, and what is in a copy that a rollback did not finish
        let next = t.p(&format!("{NEXT}/var/lib/sbctl"));
        keys_in(&kept, 1);
        keys_in(&next, 2);
        on.is_one(&next);
        assert_eq!(tidy(&on, &root, &t.p("")), [gone, &gone.replace("@broken-2026-12-01-100000", NEXT)]);
        assert!(!sh::exists(&kept) && !sh::exists(&next));
        // one that cannot be deleted
        keys_in(&kept, 1);
        on.is_one(&kept);
        on.fails.set(Some(on.log.borrow().len()));
        let why = "@broken-2026-12-01-100000 still has a folder for Secure Boot keys: couldn't delete \
                   @broken-2026-12-01-100000/var/lib/sbctl";
        assert_eq!(tidy(&on, &root, &t.p("")), [why]);
        // its own cannot be told to be whole: the copy may be the only one that is
        for file in ["db.key", "db.pem"] {
            let t = TempDir::new();
            let (on, root, [own, kept]) = two_systems(&t, Some(1), Some(1), Some(1));
            let file = format!("{own}/keys/db/{file}");
            fs::remove_file(&file).unwrap();
            fs::write(&file, "half").unwrap();
            assert_eq!(tidy(&on, &root, &t.p("")), [""; 0]);
            assert!(whole(&kept) && sh::exists(&at(&root, SIGNED_WITH)));
        }
    }

    /// A rollback of an earlier version to a snapshot from before the keys were changed: the present ones are in the system set aside.
    #[test]
    fn a_start_takes_other_keys_away_only_when_the_firmware_has_the_system_s_own() {
        let t = TempDir::new();
        let (on, root, [_, kept]) = two_systems(&t, Some(1), Some(2), Some(1));
        let stays = "@broken-2026-12-01-100000 keeps its Secure Boot keys: they're different from the system's own, which the firmware \
                     might not have";
        assert_eq!(tidy(&on, &root, &t.p("")), [stays]);
        let list = at(&root, crate::sbctl::FIRMWARE_DB);
        fs::create_dir_all(list.rsplit_once('/').unwrap().0).unwrap();
        for (has, goes) in [(2, false), (1, true)] {
            fs::write(&list, [&[7, 0, 0, 0][..], &pair(has).1].concat()).unwrap();
            assert_eq!((tidy(&on, &root, &t.p("")) == [stays], sh::exists(&kept)), (!goes, !goes), "{has}");
        }
        // what a rollback did not finish is no system's
        let next = t.p(&format!("{NEXT}/var/lib/sbctl"));
        keys_in(&next, 2);
        fs::remove_file(&list).unwrap();
        assert_eq!(tidy(&on, &root, &t.p("")).len(), 1);
        assert!(!sh::exists(&next));
    }

    /// Nobody could delete a system that was set aside while a subvolume is in it.
    #[test]
    fn a_folder_without_keys_goes_from_a_system_that_was_set_aside() {
        for own in [None, Some(1)] {
            let t = TempDir::new();
            let (on, root, [_, kept]) = two_systems(&t, own, None, None);
            fs::write(format!("{kept}/files.json"), "{}").unwrap();
            assert_eq!((tidy(&on, &root, &t.p("")), sh::exists(&kept)), (vec![], false), "{own:?}");
        }
        // one with other keys than the signing one stays while the system has none, and a plain folder in any case
        let t = TempDir::new();
        let (on, root, [_, kept]) = two_systems(&t, None, None, None);
        fs::create_dir_all(format!("{kept}/keys/PK")).unwrap();
        let plain = t.p("@rolled-back-2026-12-02-100000/var/lib/sbctl");
        fs::create_dir_all(&plain).unwrap();
        assert_eq!((tidy(&on, &root, &t.p("")), sh::exists(&kept), sh::exists(&plain)), (vec![], true, true));
    }

    #[test]
    fn a_system_without_keys_gets_those_of_the_one_set_aside() {
        let t = TempDir::new();
        let (on, root, [own, _]) = two_systems(&t, None, Some(1), Some(1));
        assert_eq!(tidy(&on, &root, &t.p("")), ["the system had no Secure Boot keys, so it got them back from @broken-2026-12-01-100000"]);
        assert!(whole(&own) && on.is_subvol(&own) && sh::exists(&at(&root, SIGNED_WITH)));
        // the copy fails: they are not gone, and the next start tries again
        let t = TempDir::new();
        let (on, root, [_, kept]) = two_systems(&t, None, Some(1), Some(1));
        on.fails.set(Some(0));
        let why = format!(
            "the system has no Secure Boot keys, and they couldn't be copied from @broken-2026-12-01-100000: couldn't copy the keys in \
             {kept}. Don't delete that system: it has the only ones, and the next start tries again"
        );
        assert_eq!(tidy(&on, &root, &t.p("")), [why]);
        assert!(whole(&kept) && sh::exists(&at(&root, SIGNED_WITH)));
        // a system on which Secure Boot was never set up only hears of them
        let t = TempDir::new();
        let (on, root, [own, kept]) = two_systems(&t, None, Some(1), None);
        let stay = "@broken-2026-12-01-100000 has Secure Boot keys, and the system has none: they stay there";
        assert_eq!(tidy(&on, &root, &t.p("")), [stay]);
        assert!(!there(&own) && whole(&kept));
    }

    /// The system at ROOT runs from a btrfs, as the kernel and its fstab have it, with these MORE lines in the two.
    fn running(root: &str, more: [&str; 2]) {
        for dir in ["/etc", "/proc/self", "/var/lib/pacman"] {
            fs::create_dir_all(at(root, dir)).unwrap();
        }
        let mounts = "1 0 0:2 / / rw - rootfs rootfs rw\n29 1 0:29 /@ / rw shared:1 - btrfs /dev/mapper/x rw,subvol=/@\n\
                      31 29 8:1 / /boot rw - vfat /dev/y rw\n";
        fs::write(at(root, "/proc/self/mountinfo"), format!("{mounts}{}", more[0])).unwrap();
        // (with a comment that is not UTF-8)
        let fstab = format!("UUID=1 / btrfs subvol=/@ 0 0\n{}", more[1]);
        fs::write(at(root, "/etc/fstab"), [b"# f\xfcr /\n", fstab.as_bytes()].concat()).unwrap();
    }

    #[test]
    fn a_start_makes_the_folder_a_subvolume_and_looks_at_the_other_systems() {
        let t = TempDir::new();
        let (on, root, [own, kept]) = two_systems(&t, None, None, None);
        running(&root, [""; 2]);
        let start = || (at_a_start(&on, &root), on.log.take());
        let folder = || {
            assert!(on.delete(&own));
            fs::create_dir(&own).unwrap();
        };
        assert_eq!(start(), (vec![], vec!["top", "delete"]), "it is one; the one that was set aside loses its own, also without keys");
        folder();
        on.log.take();
        assert_eq!(start(), (vec![], vec!["create", "flush", "replace", "flush", "top"]), "nothing to say of a folder without keys");
        // pacman is at work, whose hooks can write there
        folder();
        keys_in(&own, 1);
        keys_in(&kept, 1);
        on.is_one(&kept);
        let lock = at(&root, "/var/lib/pacman/db.lck");
        let pacman = fs::File::create(&lock).unwrap();
        on.log.take();
        let gone = "removed the copy of the Secure Boot keys from @broken-2026-12-01-100000: the system has its own";
        assert_eq!(start(), (vec![gone.into()], vec!["top", "delete"]));
        assert!(whole(&own) && !on.is_subvol(&own) && sh::exists(&lock));
        drop(pacman);
        fs::remove_file(&lock).unwrap();
        // a step that fails, and the next start
        on.fails.set(Some(0));
        let said = start().0;
        assert!(said.len() == 1 && said[0].starts_with("restore points still get a copy of the Secure Boot keys: "), "{said:?}");
        on.fails.set(Some(["create", "flush", "exchange", "flush"].len()));
        let no_top = "couldn't look for Secure Boot keys in the systems that were set aside: /dev/mapper/x: no top";
        assert_eq!(start().0, ["from now on, restore points don't include the Secure Boot keys", no_top]);
        on.fails.set(None);
        assert_eq!(start(), (vec![], vec!["top"]));
        assert!(whole(&own) && on.is_subvol(&own) && !sh::exists(&lock));
    }

    #[test]
    fn a_folder_that_is_only_not_mounted_is_not_one_without_keys() {
        let words = "/var/lib/sbctl isn't mounted, though /etc/fstab names it, so the Secure Boot keys weren't checked";
        for (point, mounted, waits) in
            [("/var/lib/sbctl", false, true), ("/var", false, true), ("/var/lib/sbctl", true, false), ("/var/log", false, false)]
        {
            let t = TempDir::new();
            let (on, root, _) = two_systems(&t, None, None, Some(1));
            let mount = format!("30 29 0:30 /@keys {point} rw - btrfs /dev/mapper/x rw\n");
            running(&root, [if mounted { &mount } else { "" }, &format!("UUID=1 {point} btrfs subvol=/@keys 0 0\n")]);
            let said = at_a_start(&on, &root);
            assert_eq!(trouble(&root).as_deref(), Some(if waits { NOT_MOUNTED } else { &said[0] }), "{point} {mounted}");
            assert_eq!((said[0] == words, said.len(), sh::exists(&at(&root, SIGNED_WITH))), (waits, 1, waits));
        }
        // nor one whose fstab cannot be read: nothing is done that cannot be taken back
        let t = TempDir::new();
        let (on, root, _) = two_systems(&t, None, None, Some(1));
        running(&root, [""; 2]);
        fs::remove_file(at(&root, "/etc/fstab")).unwrap();
        fs::create_dir(at(&root, "/etc/fstab")).unwrap();
        let why = not_mounted(&root).unwrap();
        assert!(why.starts_with("can't tell whether /var/lib/sbctl is mounted: ") && why.contains("can't be read ("), "{why}");
        assert_eq!(at_a_start(&on, &root), [format!("{why}, so the Secure Boot keys weren't checked")]);
        assert_eq!((trouble(&root), sh::exists(&at(&root, SIGNED_WITH))), (Some(why), true));
        // one that never had any needs none, and one that has them has them
        fs::remove_file(at(&root, SIGNED_WITH)).unwrap();
        assert_eq!((not_mounted(&root), trouble(&root)), (None, None));
        fs::write(at(&root, SIGNED_WITH), "").unwrap();
        keys_in(&at(&root, DIR), 1);
        assert_eq!((not_mounted(&root), trouble(&root)), (None, None));
        let said = at_a_start(&on, &root);
        assert!(said.len() == 1 && said[0].starts_with("/etc/fstab can't be read ("), "{said:?}");
        // a system on something else than btrfs
        let t = TempDir::new();
        let (on, root, _) = two_systems(&t, None, Some(1), Some(1));
        running(&root, ["32 29 8:2 / / rw - ext4 /dev/z rw\n", ""]);
        assert_eq!(at_a_start(&on, &root), [""; 0]);
        fs::remove_file(at(&root, "/proc/self/mountinfo")).unwrap();
        assert_eq!(at_a_start(&on, &root), [""; 0]);
        assert_eq!(not_mounted(&root), None, "the system's own line is not about the keys, also where nobody says what is mounted");
        assert!(on.log.take().is_empty());
    }

    #[test]
    fn without_keys_secure_boot_is_not_set_up_until_they_are_back() {
        let t = TempDir::new();
        let (on, root, [own, kept]) = two_systems(&t, None, None, Some(1));
        let there = || [SIGNED_WITH, AWAY].map(|p| sh::exists(&at(&root, p)));
        running(&root, ["", ""]);
        let line = at(&root, "/etc/kernel/cmdline");
        sh::mkdir_p(line.rsplit_once('/').unwrap().0).unwrap();
        fs::write(&line, "rw").unwrap();
        assert!(trouble(&root).unwrap().ends_with(
            "in the systems that a rollback has set aside: don't delete any of those before you \
                                                   restart"
        ));
        assert!(!gone_for_good(&root));
        // where no start looks: on another file system, and with GRUB
        let (mounts, anew) =
            (at(&root, "/proc/self/mountinfo"), "set up again: run0 labyrinth-boot-keeper new-keys, which says what to do first");
        let btrfs = fs::read(&mounts).unwrap();
        fs::write(&mounts, "29 1 8:2 / / rw - ext4 /dev/x rw\n").unwrap();
        let why = trouble(&root).unwrap();
        assert!(gone_for_good(&root) && why.starts_with("the keys for Secure Boot are gone") && why.ends_with(anew), "{why}");
        keys_in(&own, 1);
        fs::remove_file(format!("{own}/keys/db/db.pem")).unwrap();
        let why = trouble(&root).unwrap();
        assert!(
            why.contains(". Move them away first: run0 mv /var/lib/sbctl/keys /root/secure-boot-keys. ") && why.ends_with(anew),
            "{why}"
        );
        fs::write(&mounts, btrfs).unwrap();
        let why = trouble(&root).unwrap();
        assert!(why.contains("(run0 mv /var/lib/sbctl/keys /root/secure-boot-keys), and restart: your computer then looks"), "{why}");
        fs::remove_file(&line).unwrap();
        let why = trouble(&root).unwrap();
        assert!(!why.contains(" mv ") && why.ends_with("which only the installer can do"), "{why}");
        fs::remove_dir_all(format!("{own}/keys")).unwrap();
        let gone = "the keys for Secure Boot are gone, so nothing can be signed anymore. The firmware might still have the old \
                    certificate, and then nothing of this system starts with Secure Boot on. Leave it off until it's set up again, which \
                    only the installer can do";
        assert_eq!(tidy(&on, &root, &t.p("")), [gone]);
        assert_eq!((there(), missing(&root), trouble(&root).as_deref()), ([false, true], true, Some(gone)));
        // it runs, so what was signed before still starts
        let on_now = at(&root, boot::SECURE_BOOT);
        fs::create_dir_all(on_now.rsplit_once('/').unwrap().0).unwrap();
        fs::write(&on_now, [6, 0, 0, 0, 1]).unwrap();
        let why = trouble(&root).unwrap();
        assert!(
            why.contains(" anymore. Your computer still starts what was signed before. Turn off Secure Boot in the firmware's settings"),
            "{why}"
        );
        // (with systemd-boot the command does it, and the firmware has to have no keys for that)
        fs::write(&line, "rw").unwrap();
        let why = trouble(&root).unwrap();
        assert!(why.ends_with(anew), "{why}");
        fs::write(at(&root, boot::SETUP_MODE), [6, 0, 0, 0, 1]).unwrap();
        let why = trouble(&root).unwrap();
        assert!(why.ends_with("can be signed anymore. To set up Secure Boot again: run0 labyrinth-boot-keeper new-keys"), "{why}");
        fs::remove_file(&line).unwrap();
        let why = trouble(&root).unwrap();
        assert!(why.ends_with("can be signed anymore. Only the installer can set up Secure Boot again"), "{why}");
        fs::remove_file(at(&root, boot::SETUP_MODE)).unwrap();
        fs::write(&on_now, [6, 0, 0, 0, 0]).unwrap();
        assert_eq!(tidy(&on, &root, &t.p("")), [""; 0], "said once; the self-check says it from then on");
        // others than those that it belongs to
        keys_in(&own, 2);
        assert_eq!((tidy(&on, &root, &t.p("")), there()), (vec![], [false, true]));
        // theirs, and the key is damaged
        keys_in(&own, 1);
        fs::remove_file(format!("{own}/keys/db/db.key")).unwrap();
        fs::write(format!("{own}/keys/db/db.key"), "half").unwrap();
        assert_eq!((tidy(&on, &root, &t.p("")), there()), (vec![], [false, true]));
        // Secure Boot was set up anew
        keys_in(&own, 1);
        fs::write(at(&root, SIGNED_WITH), "the new one").unwrap();
        assert_eq!((tidy(&on, &root, &t.p("")), there()), (vec![], [true, true]));
        assert_eq!(fs::read(at(&root, SIGNED_WITH)).unwrap(), b"the new one");
        fs::remove_file(at(&root, SIGNED_WITH)).unwrap();
        assert_eq!(tidy(&on, &root, &t.p("")), ["the keys for Secure Boot are back, so it's set up again"]);
        assert_eq!(there(), [true, false]);
        // a system on which it was never set up
        fs::remove_file(at(&root, SIGNED_WITH)).unwrap();
        fs::remove_dir_all(&own).unwrap();
        assert!(!sh::exists(&kept), "an empty one goes too, without a word");
        assert!(!missing(&root) && tidy(&on, &root, &t.p("")).is_empty());
    }

    #[test]
    fn the_list_s_entries_with_a_file_that_is_not_on_the_root() {
        let entry = |file: &str, out: &str| format!(r#"{{"file":"{file}","output_file":"{out}"}}"#);
        let (boot, usr) = ("/boot/vmlinuz-linux", "/usr/lib/a.efi");
        let list = [
            ("k1", entry(usr, "/usr/lib/a.efi.signed")),
            (boot, entry(usr, usr)),
            ("k2", entry("/efi/a.efi", usr)),
            ("k3", entry(usr, "/boot/b.efi")),
        ];
        let json = format!("{{{}}}", list.map(|(key, entry)| format!(r#""{key}":{entry}"#)).join(","));
        assert_eq!(outside(&json), [boot, "k2", "k3"]);
        assert_eq!(outside(&format!(r#"{{"k":{}}}"#, entry(usr, usr))), [""; 0]);
        for odd in ["", "[]", "{", r#"{"k":3}"#, r#"{"/bootx":{}}"#] {
            assert_eq!(outside(odd), [""; 0], "{odd}");
        }
    }
}
