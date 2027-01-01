//! `rollback::swap`: which swap file is switched off, or on again. No test switches one.

use super::super::swap::{why, Swap};
use super::put;
use crate::testutil::TempDir;

const HEAD: &str = "Filename\tType\tSize\tUsed\tPriority\n/dev/zram0 partition 8000000 700000 100\n";
const KEPT: &str = "@broken-2026-12-30-120000";

/// The running system, set aside as KEPT, and @ beside it; the swap file is in the one named HAS. LINE: what /proc/swaps says of it.
fn beside(t: &TempDir, has: &str, line: &str, available: u64) {
    for system in ["@", KEPT] {
        put(&t.p(&format!("{system}/etc/fstab")), "UUID=1 / btrfs subvol=/@ 0 0\n/swap/swapfile none swap defaults,pri=1 0 0\n");
    }
    put(&t.p(&format!("{has}/swap/swapfile")), "swap");
    put(&t.p("swaps"), &format!("{HEAD}{line}"));
    put(&t.p("meminfo"), &format!("MemTotal: 16000000 kB\nMemFree: 1 kB\nMemAvailable:   {available} kB\n"));
}

fn at_running<T>(t: &TempDir, running: &str, ask: impl Fn(&Swap) -> T) -> T {
    ask(&Swap { running: &t.p(running), swaps: &t.p("swaps"), meminfo: &t.p("meminfo"), was_on: &t.p("was-on") })
}

#[test]
fn a_file_that_moved_while_it_was_on_is_switched_off_where_it_is_now() {
    let t = TempDir::new();
    let moved = |running: &str| at_running(&t, running, |s| s.moved(&t.p("@")));
    beside(&t, "@", "/ file 8 0 1\n", 5_000_000);
    assert_eq!(moved(KEPT), Ok(vec!["/swap/swapfile".into()]));
    assert_eq!(moved("@"), Ok(vec![]), "the system that starts next is the one that runs");
    beside(&t, "@", "", 5_000_000);
    assert_eq!(moved(KEPT), Ok(vec![]), "it was not on");
    put(&t.p(&format!("{KEPT}/mine")), "swap");
    beside(&t, "@", "/mine file 8 0 1\n", 5_000_000);
    assert_eq!(moved(KEPT), Ok(vec![]), "it was not on, only another one that did not move");
    beside(&t, "@", "/mine file 8 0 1\n/ file 8 0 0\n", 5_000_000);
    assert_eq!(moved(KEPT), Ok(vec!["/swap/swapfile".into()]));
    // without a list nobody knows which one it was, and without one that is on that is no matter
    let fstab = t.p(&format!("{KEPT}/etc/fstab"));
    std::fs::remove_file(&fstab).unwrap();
    std::fs::create_dir(&fstab).unwrap();
    assert!(moved(KEPT).unwrap_err().starts_with("/etc/fstab cannot be read ("));
    put(&t.p("swaps"), &format!("{HEAD}/mine file 8 0 1\n"));
    assert_eq!(moved(KEPT), Ok(vec![]));
    let t = TempDir::new();
    beside(&t, KEPT, "/swap/swapfile file 8 0 1\n", 5_000_000);
    assert_eq!(at_running(&t, KEPT, |s| s.moved(&t.p("@"))), Ok(vec![]), "it stayed behind");
    // each system has one: the running system's is where it was, and the other one is not on
    put(&t.p("@/swap/swapfile"), "its own");
    assert_eq!(at_running(&t, KEPT, |s| s.moved(&t.p("@"))), Ok(vec![]));
    // started from the stick: none of the systems on the partition runs
    let (disk, stick) = (TempDir::new(), TempDir::new());
    beside(&disk, "@", "/ file 8 0 1\n", 5_000_000);
    put(&stick.p("run/etc/fstab"), "/swap/swapfile none swap defaults 0 0\n");
    let swap = Swap { running: &stick.p("run"), swaps: &disk.p("swaps"), meminfo: &disk.p("meminfo"), was_on: &disk.p("was-on") };
    assert_eq!(swap.moved(&disk.p("@")), Ok(vec![]));
}

/// The kernel does not look whether it fits, and ends the program that asked when it does not.
#[test]
fn a_file_that_holds_more_than_the_memory_has_room_for_stays_on() {
    let t = TempDir::new();
    let moved = |line: &str, available: u64| {
        beside(&t, "@", line, available);
        at_running(&t, KEPT, |s| s.moved(&t.p("@")).map(|files| files.len()))
    };
    assert_eq!(moved("/ file 8000000 2048000 1\n", 2_048_000 + 1024 * 1024), Ok(1));
    assert_eq!(
        moved("/ file 8000000 2048000 1\n", 2_048_000 + 1024 * 1024 - 1),
        Err("the swap files hold 2000 MB, and 3023 MB of memory are free".into())
    );
    assert_eq!(moved("/ file 8000000 0 1\n", 1), Ok(1), "nothing has to be read");
    // which line is the moved file's is not known, so another file that is on counts too
    assert!(moved("/ file 8000000 0 1\n/mine file 8000000 2048000 0\n", 2_048_000).is_err());
    std::fs::remove_file(t.p("meminfo")).unwrap();
    assert!(at_running(&t, KEPT, |s| s.moved(&t.p("@"))).is_err(), "nobody knows how much is free");
}

#[test]
fn an_undo_without_a_restart_switches_it_on_again() {
    let t = TempDir::new();
    let missing = |line: &str| {
        beside(&t, "@", line, 5_000_000);
        at_running(&t, "@", |s| s.missing(&t.p("@")))
    };
    assert!(missing("").is_empty(), "it was off before the rollback, or never on");
    put(&t.p("was-on"), "/swap/swapfile\n");
    assert_eq!(missing(""), ["swap-swapfile.swap"]);
    assert!(missing("/swap/swapfile file 8 0 1\n").is_empty(), "it stayed on, and its path is right again");
    assert!(at_running(&t, KEPT, |s| s.missing(&t.p("@"))).is_empty(), "another system runs");
    std::fs::remove_file(t.p("@/swap/swapfile")).unwrap();
    assert!(at_running(&t, "@", |s| s.missing(&t.p("@"))).is_empty(), "there is none");
}

#[test]
fn the_log_names_the_reason_it_stays_on() {
    let says = |code: i32, what: &str| assert!(why(code).contains(what), "{}", why(code));
    says(124, "within 60 seconds");
    says(137, "the memory ran out");
    says(255, "ended with 255");
}
