//! The second copy of a FAT32's first sector (LAB-223). The first one says how the file system is laid out. Without it nothing can be
//! mounted, and the partition has no ID either by which /etc/fstab could name it; all files are still there. mkfs.fat and Windows write the
//! same sector once more, as the seventh one. What is here finds that copy and judges whether it is this partition's; the rescue asks, and
//! puts it back.
//!
//! It counts only when nothing speaks against it: it is whole, it names its own place, its layout fits into the partition, and the
//! beginning of each of the file system's tables, which stands where the copy says, is what it has to be. A first sector that tells a
//! layout by itself is never replaced: then the copy may be the rest of an earlier file system.

use super::anew::{Fat, Partition, World};

/// What the two sectors hold: all that is said of a file system stands in this many bytes, whatever the length of its sectors is.
const BYTES: u64 = 512;
/// In which of the file system's sectors the copy is, by the first one. All that write a FAT32 take this one.
const PLACE: u64 = 6;

/// What stands in the sector: its name, where, and how long. (The rest is code for computers without UEFI.)
const FIELDS: [(&str, usize, usize); 16] = [
    ("bytes in a sector", 11, 2),
    ("sectors in a cluster", 13, 1),
    ("sectors before the first table", 14, 2),
    ("tables", 16, 1),
    ("sectors, as FAT12 and FAT16 have it", 19, 2),
    ("kind of disk", 21, 1),
    ("sectors in a table, as FAT12 and FAT16 have it", 22, 2),
    ("sectors", 32, 4),
    ("sectors in a table", 36, 4),
    ("first cluster of the top folder", 44, 4),
    ("sector of the free space", 48, 2),
    ("sector of the copy", 50, 2),
    ("ID", 67, 4),
    ("name", 71, 11),
    ("kind", 82, 8),
    ("mark at the end", 510, 2),
];

#[derive(Clone, Debug, PartialEq)]
pub struct Second {
    /// the copy
    pub data: Vec<u8>,
    /// what the partition has as its first sector now
    pub first: Vec<u8>,
    /// the file system's ID, as /etc/fstab has it: ABCD-1234
    pub id: String,
    /// its name
    pub label: String,
}

fn number(b: &[u8], at: usize, n: usize) -> u64 {
    b[at..at + n].iter().rev().fold(0, |v, b| v << 8 | *b as u64)
}

/// The copy on the partition P. Err: why there is none that counts.
pub fn find(w: &dyn World, p: &Partition) -> Result<Second, String> {
    // (The kernel reads and writes such a partition 4 KiB at a time, in which the copy is as well.)
    let failing = |e| format!("its first sector cannot be read ({e}). The disk may be failing: save your own files from it first");
    let first = w.read(&p.device, 0, BYTES).map_err(failing)?;
    if tells(&first) {
        return Err("its first sector says how it is laid out, so the damage is somewhere else".into());
    }
    let mut why = "there is no second copy of its first sector".to_string();
    for sector in [512, 1024, 2048, 4096] {
        let Ok(data) = w.read(&p.device, PLACE * sector, BYTES) else { continue };
        let Ok(fat) = Fat::of(&data) else { continue };
        if fat.sector != sector {
            continue;
        }
        match fits(w, p, &fat, &data) {
            Ok(()) => {
                let id = format!("{:04X}-{:04X}", fat.id >> 16, fat.id & 0xffff);
                let label = String::from_utf8_lossy(&data[71..82]).trim_end().to_string();
                return Ok(Second { data, first, id, label });
            }
            Err(e) => why = format!("the second copy of its first sector does not fit it: {e}"),
        }
    }
    Err(why)
}

/// Whether a first sector says by itself how the file system is laid out.
pub fn tells(first: &[u8]) -> bool {
    Fat::of(first).is_ok()
}

fn fits(w: &dyn World, p: &Partition, fat: &Fat, data: &[u8]) -> Result<(), String> {
    if number(data, 50, 2) != PLACE {
        return Err("it names another place as its own".into());
    }
    let sectors = if number(data, 19, 2) != 0 { number(data, 19, 2) } else { number(data, 32, 4) };
    if sectors * fat.sector > p.size {
        return Err("its file system is larger than the partition".into());
    }
    if !(2..fat.clusters + 2).contains(&number(data, 44, 4)) {
        return Err("its top folder is outside of the file system".into());
    }
    for n in 0..fat.fats {
        let at = fat.table.0 + n * fat.table.1;
        let table = w.read(&p.device, at, BYTES).map_err(|e| format!("the file system's table {} cannot be read: {e}", n + 1))?;
        // (the first entry repeats the kind of disk; the four bits at its top are nobody's)
        if number(&table, 0, 4) & 0x0fff_ffff != 0x0fff_ff00 | number(data, 21, 1) {
            return Err(format!("the file system's table {} is not where it says", n + 1));
        }
    }
    Ok(())
}

impl Second {
    /// What differs between the first sector and the copy, one line for each thing.
    pub fn differs(&self) -> Vec<String> {
        let first = &self.first;
        if first.iter().all(|b| *b == 0) {
            return vec!["it is empty".into()];
        }
        let shown = |b: &[u8], at: usize, n: usize| match n {
            ..=4 if at == 67 || at == 510 => format!("{:0w$X}", number(b, at, n), w = 2 * n),
            ..=4 => number(b, at, n).to_string(),
            _ if b[at..at + n].iter().all(|c| *c == b' ' || c.is_ascii_graphic()) => {
                format!("\"{}\"", String::from_utf8_lossy(&b[at..at + n]).trim_end())
            }
            _ => "no text".into(),
        };
        let other = FIELDS.iter().filter(|(_, at, n)| first[*at..at + n] != self.data[*at..at + n]);
        let lines: Vec<String> = other
            .map(|(name, at, n)| format!("{name}: {}, and {} in the copy", shown(first, *at, *n), shown(&self.data, *at, *n)))
            .collect();
        lines
    }
}

#[cfg(test)]
mod tests;
