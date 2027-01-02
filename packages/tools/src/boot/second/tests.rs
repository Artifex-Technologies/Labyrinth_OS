use super::super::anew::{tests::Sim, Here};
use super::*;
use crate::testutil::TempDir;
use std::fs;
use std::process::Command;

const ID: &str = "0a0b0c0d-01";

fn on(sim: &Sim) -> Result<Second, String> {
    find(sim, &sim.partition(ID).unwrap())
}

/// The file system of the simulated disk, whose first sector is empty.
fn damaged(change: impl Fn(&mut Vec<u8>)) -> Sim {
    let sim = Sim::new();
    *sim.first.borrow_mut() = vec![0; 512];
    change(&mut sim.second.borrow_mut());
    sim
}

#[test]
fn a_copy_that_does_not_fit_the_partition_does_not_count() {
    let whole = on(&damaged(|_| {})).unwrap();
    assert_eq!((whole.id.as_str(), whole.differs()), ("00AB-12CD", vec!["the first sector is empty".to_string()]));
    type Change = fn(&mut Vec<u8>);
    let wrong: [(&str, Change); 6] = [
        ("there's no second copy of its first sector", |b| b.clear()),
        ("there's no second copy of its first sector", |b| b[510] = 0),
        ("it belongs in another place", |b| b[50] = 7),
        ("larger than the partition", |b| b[32..36].copy_from_slice(&600_100u32.to_le_bytes())),
        ("top folder is outside", |b| b[44] = 1),
        ("table 1 isn't where the copy says", |b| b[21] = 0xf0),
    ];
    for (says, change) in wrong {
        let why = on(&damaged(change)).unwrap_err();
        assert!(why.contains(says), "{why}");
    }
    // a first sector that says something by itself stays, also when the copy says something else
    let sim = Sim::new();
    sim.second.borrow_mut()[67] ^= 1;
    assert!(on(&sim).unwrap_err().contains("the damage is somewhere else"));
    // one that cannot be read
    let sim = Sim::new();
    sim.first.borrow_mut().clear();
    assert!(on(&sim).unwrap_err().contains("The disk might be failing"));
}

#[test]
fn what_differs_is_said_field_by_field() {
    let sim = Sim::new();
    {
        let mut first = sim.first.borrow_mut();
        first[11..13].fill(0);
        first[67] = 0;
        first[71..82].copy_from_slice(b"NAME       ");
        first[82] = 7;
    }
    sim.second.borrow_mut()[82..90].copy_from_slice(b"FAT32   ");
    assert_eq!(
        on(&sim).unwrap().differs(),
        [
            "bytes per sector: 0, but 512 in the copy",
            "ID: 00AB1200, but 00AB12CD in the copy",
            "name: \"NAME\", but no text in the copy",
            "kind: no text, but \"FAT32\" in the copy",
        ]
    );
}

/// Whatever makes a first sector one that counts for nothing is named: nobody is asked to agree to what he does not see.
#[test]
fn no_question_comes_without_a_difference() {
    for at in 0..512 {
        for value in [0, 1, 0xff] {
            let sim = Sim::new();
            sim.first.borrow_mut()[at] = value;
            if let Ok(s) = on(&sim) {
                assert!(!s.differs().is_empty(), "byte {at} is {value}");
            }
        }
    }
}

/// Real file systems in files: the sector comes back byte for byte, and the file check finds nothing.
#[test]
fn a_real_file_system_gets_its_first_sector_back() {
    let t = TempDir::new();
    let here = Here { find: |path| vec![path.to_string()] };
    for sector in ["512", "4096"] {
        let path = t.p(&format!("{sector}.img"));
        fs::File::create(&path).unwrap().set_len(400 << 20).unwrap();
        let mkfs = Command::new("mkfs.fat").args(["-F", "32", "-S", sector, "-s", "1", "-i", "3070CAD0", "-n", "BOOT", &path]).output();
        assert!(mkfs.expect("mkfs.fat (dosfstools) runs").status.success());
        let was = here.read(&path, 0, 512).unwrap();
        let p = here.partition(&path).unwrap();
        assert!(find(&here, &p).is_err(), "it is whole");
        for damage in [vec![0; 512], vec![0xa5; 512]] {
            here.begin_with(&path, &damage).unwrap();
            let s = find(&here, &p).unwrap();
            assert_eq!((s.id.as_str(), &s.first, &s.data), ("3070-CAD0", &damage, &was), "{sector}");
            here.begin_with(&path, &s.data).unwrap();
            assert_eq!(here.sound(&path), Ok(()));
        }
        // the damage has the copy too, or its table
        here.begin_with(&path, &vec![0; 7 * sector.parse::<usize>().unwrap()]).unwrap();
        assert_eq!(find(&here, &p).unwrap_err(), "there's no second copy of its first sector");
    }
}
