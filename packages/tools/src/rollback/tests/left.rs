//! What a rollback left in another system (rollback/left.rs): the command that moves it, and a start's own part.

use super::super::left::{behind, chosen, elsewhere, lacks, move_all, nowhere, Start};
use super::*;
use crate::hibernation::tests::swap;
use crate::testutil::TempDir;

/// The kernel of the snapshot that @ was made from.
const RELEASE: &str = "6.18.1-2-cachyos";
/// What a system goes by that has both.
const BOTH: [(&str, &str); 2] = [(".snapshots", "collection of restore points"), (SWAP, "swap file")];
const FSTAB: &str = "UUID=1 / btrfs subvol=/@ 0 0\n/swap/swapfile none swap defaults 0 0\n";

/// After a rollback: @ is the copy, which goes by both subvolumes, and KEPT the system that it set aside. Those with NAMES are in KEPT,
/// where a power cut or a program that does not know of them leaves them, with an empty folder in their place.
fn left_in_kept(t: &TempDir, names: &[&str], fake: Fake) -> (St, Rc<Seen>) {
    let (mut st, _) = rolled_back(t, false, Fake::default());
    let cur = format!("{}/@", st.top);
    put(&format!("{cur}/etc/fstab"), FSTAB);
    put(&format!("{cur}/etc/snapper/configs/root"), "");
    fs::write(format!("{cur}/{SWAP}/swapfile"), swap(4096, false)).unwrap();
    for name in names {
        sh::rename_new(&format!("{cur}/{name}"), &format!("{}/{KEPT}/{name}", st.top)).unwrap();
        fs::create_dir(format!("{cur}/{name}")).unwrap();
    }
    let seen = fake.seen.clone();
    st.ops = at_work(t, fake);
    (st, seen)
}

/// What the start of @ finds: the words, and what it lacked.
fn start(t: &TempDir, st: &St, release: &str) -> (Vec<String>, Vec<(&'static str, &'static str)>) {
    let root = format!("{}/@", st.top);
    let (pending, swaps) = (t.p("pending"), t.p("swaps"));
    let start = Start { root: &root, release, pending: &pending, swaps: &swaps };
    let lacks = lacks(&root, &|p| st.ops.is_subvol(p));
    (start.moves(&*st.ops, &st.top, &lacks), lacks)
}

/// @ has what the names say, whole, and KEPT does not.
fn moved(st: &St, names: &[&str]) {
    let (cur, kept) = (format!("{}/@", st.top), format!("{}/{KEPT}", st.top));
    for name in names {
        assert!(st.ops.is_subvol(&format!("{cur}/{name}")) && !sh::exists(&format!("{kept}/{name}")), "{name}");
    }
    assert_eq!(fs::read(format!("{cur}/{SWAP}/swapfile")).unwrap(), swap(4096, false));
    assert_eq!(fs::read_to_string(format!("{cur}/.snapshots/1/info.xml")).unwrap(), "1/info.xml");
}

#[test]
fn a_start_moves_back_what_only_one_other_system_has() {
    for names in [&[SWAP][..], &[".snapshots"], &[".snapshots", SWAP]] {
        let t = TempDir::new();
        let (st, seen) = left_in_kept(&t, names, Fake::default());
        // (the swap in memory, which each start has, is no file, and the one that somebody has beside it is another one)
        put(&format!("{}/@/mine.swap", st.top), "somebody's");
        put(&t.p("swaps"), "Filename\tType\tSize\tUsed\tPriority\n/dev/zram0 partition 8 0 100\n/mine.swap file 8 0 -2\n");
        let (said, lacked) = start(&t, &st, RELEASE);
        let one = |&(_, what): &(&str, &str)| format!("moved the {what} into the system: a rollback had left it in {KEPT}");
        assert_eq!(said, lacked.iter().map(one).collect::<Vec<_>>());
        assert_eq!(lacked.iter().map(|l| l.0).collect::<Vec<_>>(), names);
        assert_eq!(seen.count("rename "), names.len(), "one step each: {:?}", seen.log.borrow());
        moved(&st, names);
        assert_eq!(start(&t, &st, RELEASE), (vec![], vec![]), "the next start");
    }
}

/// The power goes right after the step, which the disk has or has not: at each moment one system has it, and the next start goes on.
#[test]
fn a_cut_in_the_middle_loses_nothing() {
    let t = TempDir::new();
    let (mut st, _) = left_in_kept(&t, &[SWAP], failing(&[("rename ", 1)]));
    let (said, _) = start(&t, &st, RELEASE);
    assert!(
        said.len() == 1 && said[0].contains(&format!("this start leaves it there: couldn't move {KEPT}/{SWAP} to @/{SWAP}: ")),
        "{said:?}"
    );
    // (the empty folder had gone before)
    assert!(!sh::exists(&format!("{}/@/{SWAP}", st.top)) && st.ops.is_subvol(&format!("{}/{KEPT}/{SWAP}", st.top)));
    st.ops = at_work(&t, Fake::default());
    assert_eq!(start(&t, &st, RELEASE).0.len(), 1);
    moved(&st, &[SWAP]);
    assert_eq!(start(&t, &st, RELEASE), (vec![], vec![]), "the disk had the step before the power went");
}

#[test]
fn a_start_moves_nothing_when_something_is_in_doubt() {
    type Make = fn(&TempDir, &St);
    let cases: [(&str, &str, Make); 12] = [
        ("only one of them can be the right one", RELEASE, |_, st| nested(&format!("{}/{ASIDE}", st.top), SWAP, "swapfile")),
        ("@/swap has something else in it", RELEASE, |_, st| put(&format!("{}/@/{SWAP}/mine", st.top), "")),
        ("@/swap has something else in it", RELEASE, |_, st| {
            fs::remove_dir(format!("{}/@/{SWAP}", st.top)).unwrap();
            put(&format!("{}/@/{SWAP}", st.top), "a file");
        }),
        ("a rollback or an undo waits for the restart", RELEASE, |t, _| put(&t.p("pending"), "")),
        // the system that runs is not the one that starts next
        ("a rollback or an undo waits for the restart", RELEASE, |_, st| {
            sh::rename_exchange(&format!("{}/@", st.top), &format!("{}/{KEPT}", st.top)).unwrap();
            sh::rename_exchange(&format!("{}/@/{SWAP}", st.top), &format!("{}/{KEPT}/{SWAP}", st.top)).unwrap();
            sh::rename_new(&format!("{}/{KEPT}/.snapshots", st.top), &format!("{}/@/.snapshots", st.top)).unwrap();
        }),
        ("was interrupted: @labyrinth-rollback-next is a copy", RELEASE, |_, st| put(&format!("{}/{NEXT}/{SUBVOLUME}", st.top), "")),
        ("was interrupted: @broken-X is a copy", RELEASE, |_, st| {
            put(&format!("{}/@broken-X/{MARK}", st.top), "from restore point 2 at then; previous system: @broken-X\n")
        }),
        ("the kernel that runs is none of this system's own", "6.19.0-1-cachyos", |_, _| ()),
        ("it is in use", RELEASE, |t, st| {
            put(&t.p("swaps"), &format!("Filename\tType\tSize\tUsed\tPriority\n/{KEPT}  file 8 0 -2\n"));
            // (as the kernel names it, seen from the system that runs)
            std::os::unix::fs::symlink(format!("{}/{KEPT}/{SWAP}/swapfile", st.top), format!("{}/@/{KEPT}", st.top)).unwrap();
        }),
        ("it is in use", RELEASE, |t, _| {
            put(&t.p("swaps"), "Filename\tType\tSize\tUsed\tPriority\n/swap/swapfile\\040(deleted) file 8 0 -2\n")
        }),
        ("it holds the image of a hibernated system", RELEASE, |_, st| {
            fs::write(format!("{}/{KEPT}/{SWAP}/swapfile", st.top), swap(4096, true)).unwrap()
        }),
        ("it doesn't start as a swap file does", RELEASE, |_, st| put(&format!("{}/{KEPT}/{SWAP}/swapfile", st.top), "something")),
    ];
    for (n, (why, release, make)) in cases.into_iter().enumerate() {
        let t = TempDir::new();
        let (st, seen) = left_in_kept(&t, &[SWAP], Fake::default());
        make(&t, &st);
        let there = contents(&st.top);
        let running = if n == 4 { KEPT } else { "@" };
        let root = format!("{}/{running}", st.top);
        let (pending, swaps) = (t.p("pending"), t.p("swaps"));
        let one = Start { root: &root, release, pending: &pending, swaps: &swaps };
        let said = one.moves(&*st.ops, &st.top, &BOTH);
        assert_eq!(said.len(), 1, "case {n}: {said:?}");
        assert!(said[0].contains(why), "case {n}: {said:?}");
        assert!(said[0].starts_with("the system has no swap file. @"), "case {n}: {said:?}");
        let (stays, end) = match n {
            0 => (" each have one, and this start leaves both there: ", " finish NAME"),
            _ => (" has one, and this start leaves it there: ", " finish"),
        };
        assert!(said[0].contains(stays) && said[0].ends_with(&format!(". To move it: run0 labyrinth-rollback{end}")), "case {n}: {said:?}");
        assert_eq!((contents(&st.top), seen.count("rename ")), (there, 0), "case {n}: nothing was changed");
    }
}

/// The swap file's own doubts do not keep the snapshot collection away.
#[test]
fn each_of_the_two_is_moved_for_itself() {
    let t = TempDir::new();
    let (st, _) = left_in_kept(&t, &[".snapshots", SWAP], Fake::default());
    fs::remove_file(format!("{}/{KEPT}/{SWAP}/swapfile", st.top)).unwrap();
    let (said, _) = start(&t, &st, RELEASE);
    assert!(
        said.len() == 2 && said[0].starts_with("moved the collection of restore points ") && said[1].contains(": it can't be read: "),
        "{said:?}"
    );
    assert!(st.ops.is_subvol(&format!("{}/@/.snapshots", st.top)) && st.ops.is_subvol(&format!("{}/{KEPT}/{SWAP}", st.top)));
}

/// A system that does not go by one of them is left alone by a start, and `status` still says where it is.
#[test]
fn a_start_leaves_a_system_alone_that_goes_by_neither() {
    let elsewhere = "UUID=1 / btrfs subvol=/@ 0 0\n#/swap/swapfile none swap defaults 0 0\n/home/swapfile none swap defaults 0 0\n\
                     /swap/data /mnt none bind 0 0\n";
    // (the file is in what is mounted there then, and only later in a start)
    let mounted = format!("{FSTAB}UUID=2 /swap ext4 rw 0 0\n");
    for (file, text, name) in [
        ("etc/fstab", Some(elsewhere), SWAP),
        ("etc/fstab", Some(&mounted[..]), SWAP),
        ("etc/fstab", None, SWAP),
        ("etc/snapper/configs/root", None, ".snapshots"),
    ] {
        let t = TempDir::new();
        let (st, seen) = left_in_kept(&t, &[name], Fake::default());
        let file = format!("{}/@/{file}", st.top);
        fs::remove_file(&file).unwrap();
        text.iter().for_each(|text| put(&file, text));
        assert_eq!(start(&t, &st, RELEASE), (vec![], vec![]), "{name}");
        assert_eq!(seen.count("rename "), 0);
        assert!(behind(&st).contains(&format!(" stays in {KEPT}/{name}")), "{}", behind(&st));
    }
}

/// What cannot be looked at is not called missing, and nothing is moved to its place.
#[test]
fn what_cannot_be_looked_at_is_left_alone() {
    let t = TempDir::new();
    let (mut st, seen) = left_in_kept(&t, &[SWAP], Fake::default());
    let (cur, swap) = (format!("{}/@", st.top), format!("{}/@/{SWAP}", st.top));
    fs::remove_dir(&swap).unwrap();
    std::os::unix::fs::symlink(SWAP, &swap).unwrap();
    assert_eq!(start(&t, &st, RELEASE), (vec![], vec![]), "a link to itself: where it leads cannot be told");
    sh::rename_new(&cur, &format!("{}/away", st.top)).unwrap();
    std::os::unix::fs::symlink("@", &cur).unwrap();
    let why = chosen(&st).err().unwrap();
    assert!(why.starts_with(&format!("the swap file stays in {KEPT}: @/swap can't be read: ")), "{why}");
    st.yes = true;
    assert_eq!((move_all(&mut st), seen.count("rename ")), (Err(1), 0));
}

#[test]
fn status_names_the_one_command_that_moves_them() {
    let t = TempDir::new();
    let (mut st, _) = left_in_kept(&t, &[SWAP], Fake::default());
    let one = format!(
        "The swap file stays in {KEPT}/swap/swapfile.\nThe system starts without it and can't hibernate until it's moved into @, and \
         deleting {KEPT} would delete it too.\nTo move it: run0 labyrinth-rollback finish\nOnce it's moved, it's turned on the next time \
         you start your computer.\n"
    );
    assert_eq!((behind(&st), elsewhere(&st)), (one, String::new()));
    // a system that does not go by it: the next start would not turn it on
    fs::remove_file(format!("{}/@/etc/fstab", st.top)).unwrap();
    let on = "\nIts /etc/fstab doesn't name it. Once it's moved, run this in that system to turn it on: run0 labyrinth-install-bootfinish \
              hibernation\n";
    assert!(behind(&st).ends_with(on) && !behind(&st).contains("it's turned on"), "{}", behind(&st));
    // two that have one: each is named, with the command for it
    nested(&format!("{}/{ASIDE}", st.top), SWAP, "swapfile");
    for place in [KEPT, ASIDE] {
        assert!(behind(&st).contains(&format!("\nTo move it: run0 labyrinth-rollback finish {place}\n")), "{}", behind(&st));
    }
    // from the rescue stick, and the snapshots
    let t = TempDir::new();
    (st, _) = left_in_kept(&t, &[".snapshots"], Fake { stick: true, ..Fake::default() });
    let all = behind(&st);
    assert!(
        all.starts_with(&format!("The collection of restore points stays in {KEPT}/.snapshots.\nThe system has no restore points until ")),
        "{all}"
    );
    assert!(all.ends_with("\nTo move it: labyrinth-rollback --device /dev/test finish\n"), "{all}");
    let words = format!(
        ". The collection of restore points is in {KEPT}: 'labyrinth-rollback --device /dev/test finish' moves it back into the \
                 system"
    );
    assert_eq!(elsewhere(&st), words);
    nested(&format!("{}/{ASIDE}", st.top), ".snapshots", "1/info.xml");
    let words = format!(
        ". The collection of restore points is in {KEPT} and {ASIDE}: 'labyrinth-rollback --device /dev/test finish NAME' moves it back \
         into the system"
    );
    assert_eq!(elsewhere(&st), words);
}

/// The recovery guide's own steps set the system aside under a name of theirs.
#[test]
fn a_system_that_was_set_aside_by_hand_counts_too() {
    let t = TempDir::new();
    let (mut st, _) = left_in_kept(&t, &[".snapshots", SWAP], Fake::default());
    sh::rename_new(&format!("{}/{KEPT}", st.top), &format!("{}/@set-aside", st.top)).unwrap();
    assert!(behind(&st).contains("The swap file stays in @set-aside/swap/swapfile.\n"), "{}", behind(&st));
    st.arg = "@set-aside".into();
    assert_eq!(chosen(&st).map(|(all, stay)| (all.len(), stay)), Ok((2, vec![])));
    let (said, _) = start(&t, &st, RELEASE);
    assert!(
        said.len() == 2 && said.iter().all(|line| line.ends_with(" into the system: a rollback had left it in @set-aside")),
        "{said:?}"
    );
    for other in ["@set-aside-too", "@home", "@", "set-aside"] {
        assert!(!is_other(other), "{other}");
    }
}

/// `list` goes on only with the system's own snapshots: a copy of a snapshot has an empty folder in their place.
#[test]
fn a_list_of_no_snapshots_says_where_they_are() {
    let t = TempDir::new();
    let (mut st, _) = left_in_kept(&t, &[".snapshots"], Fake::default());
    assert_eq!(listed(&st), Err(1));
    fs::remove_dir(format!("{}/@/.snapshots", st.top)).unwrap();
    assert_eq!(listed(&st), Err(1));
    st.yes = true;
    assert_eq!((move_all(&mut st), listed(&st)), (Ok(()), Ok(())));
    // nobody has them
    fs::remove_dir_all(format!("{}/@/.snapshots", st.top)).unwrap();
    assert_eq!((elsewhere(&st), listed(&st)), (String::new(), Err(1)));
}

/// What nobody has cannot be moved, and that is not all well.
#[test]
fn what_no_system_has_is_said() {
    let t = TempDir::new();
    let (mut st, seen) = left_in_kept(&t, &[".snapshots", SWAP], Fake::default());
    st.yes = true;
    for name in [".snapshots", SWAP] {
        fs::remove_dir_all(format!("{}/{KEPT}/{name}", st.top)).unwrap();
    }
    assert_eq!(
        nowhere(&st),
        "the system (@) has no collection of restore points, and no other system on /dev/test has one; the system (@) has no swap file, \
         and no other system on /dev/test has one. To make a new one, run this in that system: run0 labyrinth-install-bootfinish \
         hibernation"
    );
    assert_eq!(chosen(&st).map(|(all, stay)| (all.len(), stay)), Ok((0, vec![])));
    assert_eq!((move_all(&mut st), seen.count("rename ")), (Err(1), 0));
}

/// Ctrl+C while the partition was looked at.
#[test]
fn the_command_moves_nothing_when_it_is_stopped_before_that() {
    let t = TempDir::new();
    let (mut st, seen) = left_in_kept(&t, &[SWAP], Fake { stop_at: 1, ..Fake::default() });
    st.yes = true;
    assert_eq!((move_all(&mut st), seen.count("rename ")), (Err(1), 0));
}

#[test]
fn the_command_moves_them_after_a_yes() {
    for names in [&[SWAP][..], &[".snapshots"], &[".snapshots", SWAP]] {
        let t = TempDir::new();
        // (the swap file may be on: the kernel moves it all the same, and then it is switched off)
        let (mut st, seen) = left_in_kept(&t, names, Fake::default());
        let there = contents(&st.top);
        st.dry = true;
        assert_eq!((move_all(&mut st), contents(&st.top) == there), (Ok(()), true), "only shown");
        (st.dry, st.yes) = (false, true);
        assert_eq!(move_all(&mut st), Ok(()));
        moved(&st, names);
        assert_eq!(seen.count("note finish: moved "), names.len());
        assert!(seen.log.borrow().ends_with(&["flush".into(), "swap off".into()]), "{:?}", seen.log.borrow());
        assert_eq!(move_all(&mut st), Ok(()), "nothing is left to move");
        assert_eq!(seen.count("rename "), names.len());
    }
}

#[test]
fn the_command_says_why_it_moves_nothing() {
    let why = |st: &St| chosen(st).err().unwrap();
    let t = TempDir::new();
    let (mut st, seen) = left_in_kept(&t, &[SWAP], Fake::default());
    st.yes = true;
    // an occupied place
    put(&format!("{}/@/{SWAP}/mine", st.top), "");
    assert_eq!(why(&st), format!("the swap file stays in {KEPT}: @/swap has something else in it, which you need to check first"));
    assert_eq!(move_all(&mut st), Err(1));
    fs::remove_file(format!("{}/@/{SWAP}/mine", st.top)).unwrap();
    // two candidates: the one that is named
    nested(&format!("{}/{ASIDE}", st.top), SWAP, "swapfile");
    assert_eq!(why(&st), format!("more than one system has a swap file: {KEPT}, {ASIDE}. Choose one: run0 labyrinth-rollback finish NAME"));
    st.arg = "@broken-none".into();
    assert_eq!(why(&st), "@broken-none has nothing that the system (@) is missing; see: labyrinth-rollback status");
    assert_eq!((move_all(&mut st), seen.count("rename ")), (Err(1), 0));
    // what only one system has moves all the same, and the end says that something stayed
    let snapshots = [KEPT, "@"].map(|system| format!("{}/{system}/.snapshots", st.top));
    fs::remove_dir(&snapshots[0]).ok();
    sh::rename_new(&snapshots[1], &snapshots[0]).unwrap();
    st.arg = String::new();
    let stays = format!("more than one system has a swap file: {KEPT}, {ASIDE}. Choose one: run0 labyrinth-rollback finish NAME");
    assert_eq!(
        chosen(&st).map(|(all, stay)| (all.iter().map(|l| l.name).collect::<Vec<_>>(), stay)),
        Ok((vec![".snapshots"], vec![stays]))
    );
    assert_eq!((move_all(&mut st), seen.count("rename ")), (Err(1), 1));
    assert!(st.ops.is_subvol(&snapshots[1]) && st.ops.is_subvol(&format!("{}/{KEPT}/{SWAP}", st.top)));
    st.arg = KEPT.into();
    assert_eq!(move_all(&mut st), Ok(()));
    moved(&st, &[SWAP]);
    assert!(st.ops.is_subvol(&format!("{}/{ASIDE}/{SWAP}", st.top)), "the other one's stays");
}

#[test]
fn the_command_says_what_it_could_not_do() {
    let t = TempDir::new();
    let (mut st, seen) = left_in_kept(&t, &[".snapshots", SWAP], failing(&[("rename ", 1), ("flush", 1)]));
    st.yes = true;
    assert_eq!(move_all(&mut st), Err(1));
    let last = seen.log.borrow().last().unwrap().clone();
    let begins =
        format!("note finish: the collection of restore points stays in {KEPT}: couldn't move {KEPT}/.snapshots to @/.snapshots: ");
    assert!(last.starts_with(&begins) && last.contains("; the change couldn't be written to /dev/test: "), "{last}");
    assert!(st.ops.is_subvol(&format!("{}/@/{SWAP}", st.top)), "the other one is moved all the same");
    assert!(st.ops.is_subvol(&format!("{}/{KEPT}/.snapshots", st.top)));
}

#[test]
fn the_words_of_finish() {
    let of = |line: &str| {
        let mut st = St::default();
        let args: Vec<String> = format!("labyrinth-rollback {line}").split(' ').map(String::from).collect();
        words(&mut st, &args).map(|()| (st.cmd, st.arg, st.at_start, st.yes))
    };
    let ok = |arg: &str, start: bool, yes: bool| Ok(("finish".to_string(), arg.to_string(), start, yes));
    assert_eq!(of("finish"), ok("", false, false));
    assert_eq!(of("finish --yes @broken-X"), ok("@broken-X", false, true));
    assert_eq!(of("finish @rolled-back-X"), ok("@rolled-back-X", false, false));
    assert_eq!(of(&format!("finish {NEXT}")), ok(NEXT, false, false));
    assert_eq!(of("finish @set-aside"), ok("@set-aside", false, false));
    assert_eq!(of("finish --at-start"), ok("", true, false));
    for wrong in [
        "finish @",
        "finish 3",
        "finish @broken-X @broken-Y",
        "@broken-X",
        "--at-start",
        "status --at-start",
        "finish --at-start @broken-X",
        "finish --at-start --dry-run",
        "undo @broken-X",
    ] {
        assert_eq!(of(wrong), Err(2), "{wrong}");
    }
}
