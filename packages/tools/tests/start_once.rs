//! labyrinth-start-once as the desktop starts it, but in a sandbox that takes itself for root: the real program with its real mounts of
//! its own, on a made-up computer with one older version in the boot menu and a hibernated system on its disk. What it mounts is a folder
//! in the place of the disk. Nothing in here is this computer's: neither its firmware, its /boot, nor its disks.

mod common;
use common::{code, err, out, stub, write, TempDir};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_labyrinth-start-once");
const HIBERNATED: &str = "{\"points\":[7],\"why\":\"Your computer was hibernated and hasn't resumed yet. Starting a restore point now \
could damage your files.\",\"chosen\":null,\"password\":false}\n";
/// In a shell: what starts the program after it as one that does not want to know how its programs end.
const IGNORING: &str =
    "python3 -c 'import os, signal, sys; signal.signal(signal.SIGCHLD, signal.SIG_IGN); os.execv(sys.argv[1], sys.argv[1:])'";
/// In a shell: what is left when the program has ended.
const LEFT: &str = "grep labyrinth-hibernation /proc/self/mounts; echo end";

struct Sandbox(TempDir);

impl Sandbox {
    /// None where no sandbox can be made (CI's container).
    fn new() -> Option<Sandbox> {
        let trial = Command::new("bwrap").args("--unshare-all --uid 0 --gid 0 --ro-bind / / --proc /proc true".split(' ')).output();
        if !trial.is_ok_and(|o| o.status.success()) {
            eprintln!("skipped: bubblewrap cannot make a sandbox here");
            return None;
        }
        let s = Sandbox(TempDir::new());
        for dir in ["bin", "said", "run", "fs/@/swap", "snapshots/7/snapshot"] {
            std::fs::create_dir_all(s.0.p(dir)).unwrap();
        }
        write(&s.0.p("cmdline"), "root=UUID=made-up rootflags=subvol=@ rw\n");
        write(&s.0.p("etc/os-release"), "ID=labyrinth\n");
        write(&s.0.p("etc/kernel/cmdline"), "quiet\n");
        let entry = "title x\nsort-key labyrinth-snapshot-older\nversion 7\nuki /snapshots/7-linux-cachyos.efi\n";
        write(&s.0.p("boot/loader/entries/snapshot-7-linux-cachyos.conf"), entry);
        write(&s.0.p("boot/snapshots/7-linux-cachyos.efi"), "an image");
        // the system on the disk is hibernated
        write(&s.0.p("fs/@/etc/fstab"), "/swap/swapfile none swap defaults 0 0\n");
        let mut swap = vec![0u8; 4096];
        swap[4086..].copy_from_slice(b"S1SUSPEND\0");
        std::fs::write(s.0.p("fs/@/swap/swapfile"), swap).unwrap();
        s.stub("findmnt", "exit 1");
        s.stub("lsblk", ":");
        s.stub("bootctl", "exit 1");
        s.stub("mount", MOUNT);
        s.stub("umount", "exec /usr/bin/umount \"$@\"");
        Some(s)
    }

    /// A stand-in on the PATH; it writes down how it was called.
    fn stub(&self, name: &str, body: &str) {
        stub(&self.0.p("bin"), name, &format!("echo \"$*\" >> /computer/said/{name}\n{body}"));
    }

    /// COMMAND as root there, with the program's place in $0. Without MOUNTS, root may not mount anything.
    fn run(&self, mounts: bool, command: &str) -> Output {
        let mut c = Command::new("bwrap");
        c.args("--unshare-all --die-with-parent --uid 0 --gid 0 --clearenv --setenv PATH /computer/bin:/usr/bin".split(' '));
        c.args([if mounts { "--cap-add" } else { "--cap-drop" }, "CAP_SYS_ADMIN"]);
        c.args(
            "--ro-bind /usr /usr --symlink usr/lib /lib --symlink usr/lib /lib64 --symlink usr/bin /bin --proc /proc --dev /dev".split(' '),
        );
        c.args(["--ro-bind", BIN, "/program", "--ro-bind", &self.0.p("cmdline"), "/proc/cmdline", "--bind", &self.0.p(""), "/computer"]);
        for dir in ["etc", "boot", "run"] {
            c.args(["--bind", &self.0.p(dir), &format!("/{dir}")]);
        }
        c.args(["--bind", &self.0.p("snapshots"), "/.snapshots", "/bin/sh", "-c", command, "/program"]);
        c.stdin(Stdio::null()).output().unwrap()
    }
}

/// The stand-in for mount(8).
const MOUNT: &str = "for to; do :; done; /usr/bin/mount --bind /computer/fs \"$to\" || exit 1";

#[test]
fn a_caller_that_does_not_want_to_know_how_its_programs_end() {
    // the kernel hands that on to the programs it starts, and to theirs: no exit code of a mount could be read, and the mount stayed
    let Some(s) = Sandbox::new() else { return };
    let o = s.run(true, &format!("{IGNORING} \"$0\" list; {LEFT}"));
    assert_eq!(out(&o), format!("{HIBERNATED}end\n"), "{}", err(&o));
}

#[test]
fn a_key_in_the_terminal_or_a_timer_does_not_end_it_halfway() {
    let Some(s) = Sandbox::new() else { return };
    // (the signals that would stop it, and this test with it, are only looked for among those that it ignores)
    let ignored = "grep SigIgn /proc/$PPID/status > /computer/said/ignored";
    let ends = "INT QUIT HUP ALRM VTALRM PROF XFSZ";
    s.stub("mount", &format!("{MOUNT}; {ignored}; for s in {ends}; do kill -$s $PPID; done"));
    let o = s.run(true, &format!("\"$0\" list; ls /run | grep labyrinth; {LEFT}"));
    assert_eq!(out(&o), format!("{HIBERNATED}end\n"), "{}", err(&o));
    let ignored = common::read(&s.0.p("said/ignored"));
    let ignored = u64::from_str_radix(ignored.trim().rsplit('\t').next().unwrap(), 16).unwrap();
    for stops in [libc::SIGTSTP, libc::SIGTTIN, libc::SIGTTOU] {
        assert!(ignored >> (stops - 1) & 1 == 1, "{stops}: {ignored:x}");
    }
}

#[test]
fn nobody_else_sees_what_it_mounts_and_it_goes_with_it() {
    let Some(s) = Sandbox::new() else { return };
    s.stub("umount", "exit 1");
    s.stub("mount", &format!("{MOUNT}; cat /proc/1/mounts > /computer/said/outside"));
    // (a computer's mounts are shared with a namespace that is made from them, unlike the sandbox's own)
    let o = s.run(true, &format!("/usr/bin/mount --make-rshared / || exit 8; \"$0\" list; {LEFT}"));
    assert_eq!(out(&o), format!("{HIBERNATED}end\n"), "{}", err(&o));
    let outside = common::read(&s.0.p("said/outside"));
    assert!(outside.contains(" /computer ") && !outside.contains("labyrinth-hibernation"), "{outside}");
}

/// As in a container.
#[test]
fn without_mounts_of_its_own_it_does_not_look_and_grub_cfg_is_written_all_the_same() {
    let Some(s) = Sandbox::new() else { return };
    for words in ["list", "set 7"] {
        let o = s.run(false, &format!("\"$0\" {words}"));
        assert_eq!((code(&o), out(&o).as_str()), (1, ""), "{words}");
        assert!(err(&o).starts_with("labyrinth-start-once: couldn't set up its own mounts to look at the disk: "), "{words}: {}", err(&o));
    }
    assert!(!common::exists(&s.0.p("said/mount")) && !common::exists(&s.0.p("said/bootctl")));
    assert_eq!(code(&s.run(false, "\"$0\" cancel")), 0);
    // a system that starts through GRUB
    std::fs::remove_file(s.0.p("etc/kernel/cmdline")).unwrap();
    s.stub("findmnt", "for dir; do :; done; case $dir in /) echo btrfs 12-34;; /boot/efi) echo vfat AB-CD;; *) exit 1;; esac");
    let o = s.run(false, &format!("{IGNORING} \"$0\" --grub"));
    assert!(code(&o) == 0 && out(&o).contains("/EFI/Labyrinth/start-once-12-34.env"), "{}{}", out(&o), err(&o));
}
