//! labyrinth-grub-snapshots as grub-btrfs runs it. (What it makes of a menu is tested in src/grub_snapshots.rs.)

mod common;
use common::{code, out, read, stub, write, TempDir};
use std::process::Command;

/// The exit code is the one of GRUB's own check, whatever could be done with the menu, and nothing goes to the output.
#[test]
fn it_ends_as_grub_s_own_check_does() {
    let t = TempDir::new();
    let menu = "menuentry 'x' { echo }\n";
    write(&t.p("menu"), menu);
    stub(&t.p(""), "logger", "exit 0");
    let ends = |args: &[String]| {
        let o = Command::new(env!("CARGO_BIN_EXE_labyrinth-grub-snapshots")).args(args).env("PATH", t.p("")).output().unwrap();
        assert_eq!(out(&o), "", "{args:?}");
        code(&o)
    };
    for end in [0, 1] {
        stub(&t.p(""), "grub-script-check", &format!("echo said; exit {end}"));
        assert_eq!([ends(&[t.p("menu")]), ends(&[t.p("none")])], [end; 2]);
    }
    assert_eq!([ends(&[]), ends(&["--help".into()])], [2; 2]);
    // (no menu of GRUB's in this box, or one that this may not write to)
    assert_eq!(ends(&["--menu".into()]), 0);
    // also when nobody takes what it says
    for (args, end) in [(vec![t.p("menu")], 1), (vec![], 2), (vec!["--menu".into()], 0)] {
        let full = std::fs::File::options().write(true).open("/dev/full").unwrap();
        let mut c = Command::new(env!("CARGO_BIN_EXE_labyrinth-grub-snapshots"));
        let s = c.args(&args).env("PATH", t.p("")).env_remove("JOURNAL_STREAM").stderr(full).status().unwrap();
        assert_eq!(s.code(), Some(end), "{args:?}");
    }
    assert_eq!(read(&t.p("menu")), menu);
}

/// grub-btrfs has put its menu aside while this runs: the old one is in its place again before anything else is done.
#[test]
fn the_old_menu_is_back_before_the_new_one_is_looked_at() {
    let t = TempDir::new();
    write(&t.p("grub-btrfs.new"), "new\n");
    write(&t.p("grub-btrfs.cfg.bkp"), "old\n");
    stub(&t.p(""), "logger", "exit 0");
    stub(&t.p(""), "grub-script-check", &format!("read -r menu < {}; [ \"$menu\" = old ]", t.p("grub-btrfs.cfg")));
    let mut c = Command::new(env!("CARGO_BIN_EXE_labyrinth-grub-snapshots"));
    let o = c.arg(t.p("grub-btrfs.new")).env("PATH", t.p("")).output().unwrap();
    assert_eq!(code(&o), 0);
    assert_eq!([read(&t.p("grub-btrfs.new")), read(&t.p("grub-btrfs.cfg.bkp"))], ["new\n", "old\n"]);
}
