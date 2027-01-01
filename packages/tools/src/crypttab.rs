//! /etc/crypttab of a system that is looked at from outside (LAB-272): what its names for opened disks stand for. With Encrypt ticked,
//! Yggdrasil's installer also encrypts /home, /var, /srv and swap when they have partitions of their own (YGG-785). The running system
//! opens those with a key file each, which is on the encrypted / in `KEYS`.

use crate::hibernation::udev_link;
use std::collections::{BTreeMap, BTreeSet};

/// Where the key files are, a root-only folder (systemd's own place for them).
pub const KEYS: &str = "/etc/cryptsetup-keys.d/";

/// One line: the name of the opened disk under /dev/mapper, the encrypted partition as an fstab would name it, and its key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub name: String,
    pub device: String,
    pub key: String,
    options: String,
}

impl Line {
    /// mkinitcpio's sd-encrypt copies this line into the start-up image, which then opens the disk.
    fn early(&self) -> bool {
        self.options.split(',').any(|o| o == "x-initrd.attach")
    }

    /// Its partition's UUID, in whatever way the line names it by that (quotes, large letters, udev's link). None: it names it otherwise.
    pub fn uuid(&self) -> Option<String> {
        Some(udev_link(&self.device)?.strip_prefix("/dev/disk/by-uuid/")?.to_lowercase())
    }

    /// The path of its key file in the system: without one in the line, where systemd looks for it then, and it may not be there. None: it
    /// is no plain path (a TPM, a USB stick).
    pub fn key_file(&self) -> Option<String> {
        let key = if ["", "none", "-"].contains(&self.key.as_str()) { format!("{KEYS}{}.key", self.name) } else { self.key.clone() };
        let plain = key.starts_with('/') && !key.starts_with("/dev/") && !key.contains(':') && !key.split('/').any(|c| c == "..");
        plain.then_some(key)
    }

    /// The part of that file which is the key, as cryptsetup's options; none: all of it.
    pub fn key_part(&self) -> Vec<String> {
        let number = |o: &str, key: &str| o.strip_prefix(key)?.parse::<u64>().ok().filter(|n| *n > 0);
        let part = |o: &str| {
            ["keyfile-size", "keyfile-offset"].iter().find_map(|k| Some([format!("--{k}"), number(o, &format!("{k}="))?.to_string()]))
        };
        self.options.split(',').filter_map(part).flatten().collect()
    }

    /// The installer made this line for a swap partition: `ID-swap` or `ID-swap2`, with a key file of that name.
    pub fn is_own_swap(&self) -> bool {
        let role = self.name.rsplit_once('-').map(|(_, r)| r.trim_end_matches(|c: char| c.is_ascii_digit()));
        role == Some("swap") && self.key == format!("{KEYS}{}.key", self.name)
    }
}

/// All lines of a crypttab, read once: a file made up to do harm may have a hundred thousand.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Table {
    lines: BTreeMap<String, Line>,
    /// the names and the partitions' UUIDs of the lines that the start-up image has
    early: BTreeSet<String>,
    /// one of those names its partition otherwise, so it may be any
    unsure: bool,
}

impl Table {
    pub fn of(text: &str) -> Table {
        let mut table = Table::default();
        for l in text.lines().filter(|l| !l.trim_start().starts_with('#')) {
            let mut f = l.split([' ', '\t']).filter(|f| !f.is_empty()).map(String::from);
            let (Some(name), Some(device)) = (f.next(), f.next()) else { continue };
            let line = Line { name, device, key: f.next().unwrap_or_default(), options: f.next().unwrap_or_default() };
            if line.early() {
                table.unsure |= line.uuid().is_none();
                table.early.extend([line.name.clone()].into_iter().chain(line.uuid()));
            }
            // systemd goes by the first of a name
            table.lines.entry(line.name.clone()).or_insert(line);
        }
        table
    }

    /// The line for what an fstab calls SPEC (/dev/mapper/NAME).
    pub fn get(&self, spec: &str) -> Option<&Line> {
        self.lines.get(spec.strip_prefix("/dev/mapper/")?)
    }

    /// Any line of the same name or partition as LINE is in the start-up image, wherever it is in the file, or may be.
    pub fn is_early(&self, line: &Line) -> bool {
        self.unsure || self.early.contains(&line.name) || line.uuid().is_some_and(|uuid| self.early.contains(&uuid))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_name_stands_for() {
        let text = "# <name> <device> <key file> <options>\n\
                    labyrinth-root UUID=r none x-initrd.attach\n\
                    \tlabyrinth-home\t UUID=h  /etc/cryptsetup-keys.d/labyrinth-home.key\n\
                    labyrinth-home UUID=other none\n\
                    #off UUID=o /etc/cryptsetup-keys.d/off.key\n\
                    half\n\
                    asks UUID=a\n\
                    early UUID=e /etc/cryptsetup-keys.d/early.key luks,x-initrd.attach\n\
                    random /dev/sda3 /dev/urandom swap\n\
                    up UUID=u /etc/cryptsetup-keys.d/../shadow\n\
                    trim UUID=t /etc/cryptsetup-keys.d/trim.key discard,nofail\n\
                    stick UUID=s /key:LABEL=stick\n\
                    x-swap2 UUID=2 /etc/cryptsetup-keys.d/x-swap2.key\n\
                    y-swap UUID=3 none\n\
                    again UUID=2 none x-initrd.attach\n\
                    x-swap2 UUID=9 none\n";
        let table = Table::of(text);
        let home = table.get("/dev/mapper/labyrinth-home").unwrap();
        assert_eq!((home.device.as_str(), home.key.as_str()), ("UUID=h", "/etc/cryptsetup-keys.d/labyrinth-home.key"), "the first one");
        let named = |is: &dyn Fn(&Line) -> bool| table.lines.values().filter(|l| is(l)).map(|l| l.name.as_str()).collect::<Vec<_>>();
        let file = |name: &str| table.lines[name].key_file();
        assert_eq!(named(&|l| l.key_file().is_none()), ["random", "stick", "up"]);
        assert_eq!(file("trim").as_deref(), Some("/etc/cryptsetup-keys.d/trim.key"));
        assert_eq!([file("asks"), file("y-swap")], ["asks", "y-swap"].map(|n| Some(format!("{KEYS}{n}.key"))), "systemd's own place");
        assert_eq!(named(&|l| table.is_early(l)), ["again", "early", "labyrinth-root", "x-swap2"], "x-swap2 by its partition");
        assert_eq!(named(&Line::is_own_swap), ["x-swap2"]);
        for none in ["/dev/mapper/off", "/dev/mapper/#off", "/dev/mapper/half", "UUID=h", "/dev/sda3", "labyrinth-home"] {
            assert_eq!(table.get(none), None, "{none}");
        }
    }

    #[test]
    fn a_partition_has_one_uuid_however_it_is_written() {
        for (device, uuid) in [
            ("UUID=5B-c", Some("5b-c")),
            ("UUID=\"5b-c\"", Some("5b-c")),
            ("/dev/disk/by-uuid/5b-c", Some("5b-c")),
            ("PARTUUID=5b-c", None),
            ("/dev/sda5", None),
        ] {
            let table = Table::of(&format!("late UUID=5b-c {KEYS}late.key\nearly {device} none x-initrd.attach\n"));
            assert_eq!(table.lines["early"].uuid().as_deref(), uuid, "{device}");
            assert!(table.is_early(&table.lines["late"]), "{device}: it is that one, or may be");
        }
        let table = Table::of(&format!("late UUID=5b-c {KEYS}late.key\nearly UUID=6 none x-initrd.attach\n"));
        assert!(!table.is_early(&table.lines["late"]));
    }

    #[test]
    fn a_key_that_is_a_part_of_its_file() {
        let of = |options: &str| Table::of(&format!("x UUID=1 /k {options}")).lines["x"].key_part().join(" ");
        assert_eq!(of("luks,keyfile-offset=16,discard,keyfile-size=512"), "--keyfile-offset 16 --keyfile-size 512");
        for all in ["", "luks,size=512", "keyfile-size=", "keyfile-size=0", "keyfile-size=-1", "keyfile-size=1k"] {
            assert_eq!(of(all), "", "{all}");
        }
    }
}
