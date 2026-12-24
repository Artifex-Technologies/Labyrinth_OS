//! What a restart must not make a system forget about an update (LAB-213). What labyrinth-package-hold knows of one (package_hold.rs)
//! and its note for the desktop (update_end.rs) lie in /run, and a power cut ends an update without a word. So the packages that are to
//! be installed again are in `FILE` too, and those of a transaction are there before pacman changes the first of them.
//!
//! A snapshot of the system has the file inside, and a rollback makes a system of a snapshot. What was to be installed again there is so
//! in the new system too. The transaction that was under way is another system's: snap-pac takes its snapshot after it was written down
//! and before it changes anything. So that part says which btrfs subvolume it is about, and in any other it says nothing.

use crate::boot::{at, sync_dir, write_synced};
use crate::sh;
use serde_json::{json, Map, Value};
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io;

pub const FILE: &str = "/var/lib/labyrinth/update.json";

/// A transaction that is under way.
#[derive(Clone, Debug, PartialEq)]
pub struct Open {
    /// The packages that it changes, each with what pacman knew of it before (`update_end::known`).
    pub packages: Vec<(String, Option<String>)>,
    /// how long pacman's log was
    pub log: u64,
}

impl Open {
    /// Whether pacman knows something else of one of its packages NOW (`update_end::known`).
    pub fn changed(&self, now: &HashMap<String, String>) -> bool {
        self.packages.iter().any(|(name, was)| now.get(name) != was.as_ref())
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Unfinished {
    /// the packages of transactions that were cut short, which have to be installed again
    pub left: BTreeSet<String>,
    /// Those of them that a killed pacman had taken out of its database and not put in again: `repair` has them count as installed by
    /// the person, as they may have been.
    pub lost: BTreeSet<String>,
    pub open: Option<Open>,
}

/// The btrfs subvolume that is the root of the system at ROOT, by its number; "" on another file system, which has no snapshots.
fn subvolume(root: &str) -> String {
    let mounts = sh::cat(&at(root, "/proc/self/mountinfo")).unwrap_or_default();
    // (the last one lies on top)
    let on = mounts.lines().rfind(|l| l.split(' ').nth(4) == Some("/"));
    on.and_then(|l| l.split([' ', ',']).find_map(|w| w.strip_prefix("subvolid="))).unwrap_or_default().into()
}

impl Unfinished {
    /// What the system at ROOT has written down; nothing where the file cannot be read.
    pub fn read(root: &str) -> Unfinished {
        let v: Value = fs::read(at(root, FILE)).ok().and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default();
        let own = v["subvolume"] == subvolume(root);
        let names = |key: &str| v[key].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(String::from)).collect();
        let package = |(name, was): (&String, &Value)| (name.clone(), was.as_str().map(String::from));
        let open = v["open"]
            .as_object()
            .filter(|_| own)
            .map(|p| Open { packages: p.iter().map(package).collect(), log: v["log"].as_u64().unwrap_or(0) });
        Unfinished { left: names("left"), lost: names("lost"), open }
    }

    /// Written for the system at ROOT, and on its disk after this. With nothing to say there is no file.
    pub fn write(&self, root: &str) -> io::Result<()> {
        let path = at(root, FILE);
        let folder = path.rsplit_once('/').map_or("", |p| p.0);
        if *self == Unfinished::default() {
            return if sh::exists(&path) { fs::remove_file(&path).and_then(|()| sync_dir(folder)) } else { Ok(()) };
        }
        let mut v = json!({ "subvolume": subvolume(root), "left": self.left, "lost": self.lost });
        if let Some(open) = &self.open {
            v["open"] = open.packages.iter().map(|(name, was)| (name.clone(), json!(was))).collect::<Map<_, _>>().into();
            v["log"] = open.log.into();
        }
        sh::mkdir_p(folder)?;
        write_synced(&path, format!("{v}\n").as_bytes(), 0o644)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use std::os::unix::fs::MetadataExt;

    /// The system in D has its root in the subvolume with this NUMBER.
    pub fn in_subvolume(d: &TempDir, number: u32) {
        let mounts = format!(
            "21 1 0:20 / / rw - rootfs none rw\n\
             60 21 0:25 /@ / rw,noatime shared:1 - btrfs /dev/mapper/a rw,compress=zstd:3,subvolid={number},subvol=/@\n\
             61 60 0:25 /@log /var/log rw,noatime shared:2 - btrfs /dev/mapper/a rw,subvolid=9,subvol=/@log\n"
        );
        fs::create_dir_all(d.p("proc/self")).unwrap();
        fs::write(d.p("proc/self/mountinfo"), mounts).unwrap();
    }

    #[test]
    fn what_was_under_way_is_about_the_subvolume_that_it_was_written_in() {
        let d = TempDir::new();
        let (root, path) = (d.p(""), d.p(&FILE[1..]));
        let one = |n: &str| BTreeSet::from([n.to_string()]);
        let open = Open { packages: vec![("mesa".into(), Some("mesa-1-1 5".into())), ("new".into(), None)], log: 77 };
        let all = Unfinished { left: one("bash"), lost: one("zlib"), open: Some(open) };
        assert_eq!(Unfinished::read(&root), Unfinished::default());
        // without btrfs, and in a subvolume of it
        let elsewhere = Unfinished { open: None, ..all.clone() };
        for number in [None, Some(256)] {
            if let Some(n) = number {
                in_subvolume(&d, n);
                assert_eq!(subvolume(&root), "256");
                assert_eq!(Unfinished::read(&root), elsewhere);
            }
            all.write(&root).unwrap();
            assert_eq!(Unfinished::read(&root), all);
            assert_eq!(fs::metadata(&path).unwrap().mode() & 0o7777, 0o644, "only root writes it");
        }
        // a rollback to a snapshot with the file inside, and its undo
        in_subvolume(&d, 300);
        assert_eq!(Unfinished::read(&root), elsewhere);
        in_subvolume(&d, 256);
        assert_eq!(Unfinished::read(&root), all);
        // one that was cut short itself says nothing
        fs::write(&path, &fs::read(&path).unwrap()[..40]).unwrap();
        assert_eq!(Unfinished::read(&root), Unfinished::default());
        for _ in 0..2 {
            Unfinished::default().write(&root).unwrap();
            assert!(!sh::exists(&path));
        }
    }
}
