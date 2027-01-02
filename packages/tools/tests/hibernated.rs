//! labyrinth-hibernated as the desktop starts it, but in a sandbox that takes itself for root: the real program with its real
//! mounts of its own, and stand-ins for the programs that read a disk. The stand-in for mount(8) shows a folder in the place of a
//! disk's file system. A disk of this computer lends its name and nothing else: a sandbox may not open it.

mod common;
use common::{code, err, out, stub, write, TempDir};
use std::os::unix::fs::FileTypeExt;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_labyrinth-hibernated");

/// In a shell: waits until the condition holds, 20 seconds at most.
fn until(condition: &str) -> String {
    format!("n=0; until {condition}; do n=$((n + 1)); [ $n -lt 400 ] || exit 9; sleep 0.05; done")
}

/// The first page of a swap area, hibernated into or not.
fn swap(hibernated: bool) -> Vec<u8> {
    let mut page = vec![0u8; 4096];
    page[4086..].copy_from_slice(if hibernated { b"S1SUSPEND\0" } else { b"SWAPSPACE2" });
    page
}

/// In a stand-in: its process id as the rest of the sandbox sees it. (Its own is one of the namespace that it is in.)
const PID: &str = "read -r pid rest < /proc/self/stat; echo $pid > /computer/said/pid";

/// In a shell: waits until the stand-in that wrote its `PID` is gone.
fn gone() -> String {
    until("! [ -e /proc/$(cat /computer/said/pid) ]")
}

/// In a shell: from here on /computer/hangs/disk is a disk that does not answer. (Whoever opens it waits for the program behind that
/// file system, and here is none.)
const HANGS: &str = "mkdir /computer/hangs; exec 9<>/dev/fuse \
&& /usr/bin/mount -i -t fuse -o fd=9,rootmode=40000,user_id=0,group_id=0 hangs /computer/hangs || exit 8";

/// What is said then.
const HUNG: &str = "unknown\na disk didn't respond within 9 seconds\n";

struct Sandbox {
    dir: TempDir,
    /// a disk of this computer
    disk: String,
    /// its folder `btrfs` is the kernel's list of each btrfs that is mounted
    btrfs: bool,
}

impl Sandbox {
    /// A computer with one disk, which holds a file system of KIND with a hibernated Labyrinth system in FOLDER of it. None where
    /// there is no disk, or no sandbox can be made (CI's container).
    fn new(kind: &str, folder: &str) -> Option<Sandbox> {
        let trial = Command::new("bwrap").args("--unshare-all --uid 0 --gid 0 --ro-bind / / --proc /proc true".split(' ')).output();
        let disks = std::fs::read_dir("/sys/class/block").into_iter().flatten().flatten();
        let disk = disks
            .map(|d| format!("/dev/{}", d.file_name().to_string_lossy()))
            .find(|d| std::fs::metadata(d).is_ok_and(|m| m.file_type().is_block_device()));
        let (true, Some(disk)) = (trial.is_ok_and(|o| o.status.success()), disk) else {
            eprintln!("skipped: no disk, or bubblewrap couldn't make a sandbox here");
            return None;
        };
        let s = Sandbox { dir: TempDir::new(), disk, btrfs: false };
        for d in ["bin", "said", "run"] {
            std::fs::create_dir(s.dir.p(d)).unwrap();
        }
        let system = |file: &str| s.dir.p(&format!("fs/{folder}/{file}"));
        write(&system("etc/os-release"), "ID=labyrinth\n");
        write(&system("etc/fstab"), "/swap/swapfile none swap defaults 0 0\n");
        std::fs::create_dir(system("swap")).unwrap();
        std::fs::write(system("swap/swapfile"), swap(true)).unwrap();
        s.stub("blkid", &format!("echo {kind}"));
        s.stub("findmnt", "exit 1");
        s.list(&format!(r#"{{"kname":"{}","fstype":"{kind}","hotplug":false}}"#, s.disk));
        s.stub("mount", "for to; do :; done; exec /usr/bin/mount --bind /computer/fs \"$to\"");
        s.stub("umount", "exec /usr/bin/umount \"$@\"");
        Some(s)
    }

    /// A stand-in on the PATH; it writes down how it was called.
    fn stub(&self, name: &str, body: &str) {
        stub(&self.dir.p("bin"), name, &format!("echo \"$*\" >> /computer/said/{name}\n{body}"));
    }

    /// What lsblk says this computer has.
    fn list(&self, disks: &str) {
        self.stub("lsblk", &format!(r#"echo '{{"blockdevices":[{disks}]}}'"#));
    }

    fn said(&self, name: &str) -> String {
        common::read(&self.dir.p(&format!("said/{name}")))
    }

    /// COMMAND as root there, with the program's place in $0 and the disk in $1.
    fn start(&self, command: &str) -> Child {
        let mut c = Command::new("bwrap");
        c.args("--unshare-all --die-with-parent --uid 0 --gid 0 --cap-add CAP_SYS_ADMIN --clearenv".split(' '));
        c.args("--setenv PATH /computer/bin:/usr/bin --ro-bind /usr /usr --symlink usr/lib /lib --symlink usr/lib /lib64".split(' '));
        // (this computer's own /dev, since a disk that is mounted into another one is not in it for `named_device`; but no loop devices)
        c.args("--symlink usr/bin /bin --ro-bind /sys /sys --proc /proc --dev-bind /dev /dev --dir /mnt".split(' '));
        if std::path::Path::new("/dev/loop-control").exists() {
            c.args(["--dev-bind", "/dev/null", "/dev/loop-control"]);
        }
        if self.btrfs {
            c.args(["--ro-bind", &self.dir.p("btrfs"), "/sys/fs/btrfs"]);
        }
        c.args(["--ro-bind", BIN, "/program"]);
        c.args(["--bind", &self.dir.p(""), "/computer", "--bind", &self.dir.p("run"), "/run"]);
        c.args(["/bin/sh", "-c", command, "/program", &self.disk]);
        c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap()
    }

    fn run(&self, command: &str) -> Output {
        self.start(command).wait_with_output().unwrap()
    }
}

#[test]
fn a_hibernated_system_is_found_without_its_log() {
    let Some(s) = Sandbox::new("btrfs", "@") else { return };
    let o = s.run("\"$0\" \"$1\"; code=$?; cat /proc/self/mounts >&2; ls /run /mnt | grep labyrinth; exit $code");
    let want = "image\nthe system on it is hibernated: the swap file /swap/swapfile has an image of everything that was open\n";
    assert_eq!((code(&o), out(&o).as_str()), (0, want), "{}", err(&o));
    let said = s.said("mount");
    let (args, to) = said.trim_end().rsplit_once(' ').unwrap();
    assert_eq!(args, format!("-t btrfs -o ro,rescue=nologreplay,nosuid,nodev,noexec,subvolid=5 {}", s.disk));
    assert!(to.starts_with("/mnt/labyrinth-hibernation."), "{to}");
    assert!(!err(&o).contains("/mnt"), "nothing of it is left mounted: {}", err(&o));
    for (program, asked) in [
        ("lsblk", "-J -p -o NAME,KNAME,FSTYPE,TYPE,HOTPLUG,RM,TRAN,UUID,LABEL,PARTUUID,PARTLABEL".to_string()),
        ("blkid", format!("-p -o value -s TYPE {}", s.disk)),
    ] {
        assert_eq!(s.said(program), format!("{asked}\n"));
    }
    assert!(s.said("findmnt").lines().all(|l| l.ends_with(&format!(" {}", s.disk))), "{}", s.said("findmnt"));
    std::fs::write(s.dir.p("fs/@/swap/swapfile"), swap(false)).unwrap();
    assert_eq!(out(&s.run("\"$0\" \"$1\"")), "none\n");
    // the system that this runs in knows its own
    write(&s.dir.p("fs/@/etc/os-release"), "ID=own\n");
    for (this_one, answer) in [("ID=another", "other\n"), ("ID=own", "none\n")] {
        assert_eq!(out(&s.run(&format!("mkdir /etc; echo {this_one} > /etc/os-release; \"$0\" \"$1\""))), answer, "{this_one}");
    }
    // whose terminal it is does not matter: nobody can stop it there with Ctrl+Z, while it has a disk mounted
    let session = |of: &str| s.said(of).split_whitespace().nth(5).map(String::from);
    s.stub("findmnt", "cat /proc/self/stat > /computer/said/inside; exit 1");
    s.run("cat /proc/self/stat > /computer/said/outside; \"$0\" \"$1\"");
    assert!(session("inside").is_some() && session("inside") != session("outside"), "{}{}", s.said("inside"), s.said("outside"));
}

#[test]
fn only_root_gets_an_answer() {
    let Some(s) = Sandbox::new("btrfs", "@") else { return };
    let o = s.run("unshare --user \"$0\" \"$1\"");
    assert_eq!((code(&o), out(&o).as_str()), (2, ""));
    assert_eq!(err(&o), "labyrinth-hibernated: needs root (run it with pkexec)\n");
}

#[test]
fn a_disk_is_asked_about_by_a_path_in_dev() {
    let Some(s) = Sandbox::new("btrfs", "@") else { return };
    // another path would tell what is in a folder that is closed to whoever asks: these lead to the disk when the folder is there
    let ask = "ln -s \"$1\" /computer/link; mkdir /computer/closed
for path in /computer/link /computer/closed/../../$1 /computer/none/../../$1 /dev/../$1 /computer/none; do
\"$0\" $path 2>&1 | sed \"s|$path|IT|\"; \"$0\" $path 2>/dev/null; echo $?; done";
    let o = s.run(ask);
    assert_eq!(out(&o), "labyrinth-hibernated: IT isn't a disk or partition\n2\n".repeat(5), "{}", err(&o));
    // udev's links for it, when it has some
    let links = ["diskseq", "path", "id", "uuid"].iter().flat_map(|by| std::fs::read_dir(format!("/dev/disk/by-{by}"))).flatten().flatten();
    let link = links.map(|l| l.path()).find(|l| std::fs::canonicalize(l).is_ok_and(|to| to == std::path::Path::new(&s.disk)));
    if let Some(link) = link {
        assert!(out(&s.run(&format!("\"$0\" '{}'", link.display()))).starts_with("image\n"), "{link:?}");
    }
}

#[test]
fn a_btrfs_over_two_disks_is_mounted_under_the_name_of_one() {
    let Some(mut s) = Sandbox::new("btrfs", "@") else { return };
    // (the kernel's list of those that are mounted is there when it knows btrfs)
    if !std::path::Path::new("/sys/fs/btrfs").exists() {
        return;
    }
    s.stub("findmnt", "for last; do :; done; [ $last = /dev/second ] && echo 'btrfs rw,relatime' || exit 1");
    for (disks, answer) in [(vec!["second"], "image\n"), (vec!["second", &s.disk.clone()[5..]], "unknown\nit's mounted already")] {
        disks.iter().for_each(|d| write(&s.dir.p(&format!("btrfs/some-uuid/devices/{d}")), ""));
        s.btrfs = true;
        let o = s.run("\"$0\" \"$1\"");
        assert!(out(&o).starts_with(answer), "{disks:?}: {}{}", out(&o), err(&o));
    }
}

#[test]
fn anybody_may_give_a_mount_the_name_of_a_disk() {
    let Some(s) = Sandbox::new("btrfs", "@") else { return };
    // through FUSE: that is not the disk
    s.stub("findmnt", "echo 'fuse.x rw,nosuid,nodev'");
    assert!(out(&s.run("\"$0\" \"$1\"")).starts_with("image\n"));
    // and whatever is mounted from the disk itself by the time that it is looked at: the look replays no log
    std::fs::remove_file(s.dir.p("said/findmnt")).unwrap();
    s.stub("findmnt", "[ $(wc -l < /computer/said/findmnt) = 1 ] || echo 'btrfs rw,relatime'");
    assert!(out(&s.run("\"$0\" \"$1\"")).starts_with("image\n"));
    let said = s.said("mount");
    assert!(said.lines().count() == 2 && said.lines().all(|l| l.starts_with("-t btrfs -o ro,rescue=nologreplay,")), "{said}");
}

#[test]
fn an_ext4_or_xfs_is_never_mounted_from_the_disk_itself() {
    // the kernel would write to an ext4, whatever the options; there is no loop device in the sandbox
    for kind in ["ext4", "xfs"] {
        let Some(s) = Sandbox::new(kind, "") else { return };
        let o = s.run("\"$0\" \"$1\"");
        let text = out(&o);
        assert!(text.starts_with("unknown\n") && text.contains("without the kernel writing to it: no loop device"), "{text}{}", err(&o));
        assert_eq!(s.said("mount"), "", "{kind}");
    }
}

#[test]
fn a_system_on_another_disk_counts() {
    // two disks: the one asked about holds only files, and the hibernated system on the other one names it in its fstab
    let Some(s) = Sandbox::new("btrfs", "@") else { return };
    let mounts = |line: &str| write(&s.dir.p("fs/@/etc/fstab"), &format!("/swap/swapfile none swap defaults 0 0\n{line}\n"));
    s.stub("blkid", "echo vfat");
    let list = |own: &str| {
        s.list(&format!(
            r#"{{"kname":"{}","fstype":"vfat","uuid":"AB-1",{own}}},{{"kname":"/dev/other","fstype":"btrfs","hotplug":false}}"#,
            s.disk
        ))
    };
    list(r#""hotplug":false"#);
    for name in ["UUID=AB-1".to_string(), s.disk.clone()] {
        mounts(&format!("{name} /data vfat defaults 0 2"));
        let o = s.run("\"$0\" \"$1\"");
        assert_eq!(out(&o), "image\nthe system on /dev/other is hibernated and uses it as /data\n", "{name}: {}", err(&o));
    }
    // a name of the disk that anybody can make
    let link = format!("/dev/shm/labyrinth-tools-hibernated-{}", std::process::id());
    if std::os::unix::fs::symlink(&s.disk, &link).is_ok() {
        mounts(&format!("{link} /data vfat defaults 0 2"));
        let o = s.run("\"$0\" \"$1\"");
        std::fs::remove_file(&link).unwrap();
        assert_eq!(out(&o), "other\n", "{}", err(&o));
    }
    list(r#""hotplug":false,"tran":"usb""#);
    assert_eq!(out(&s.run("\"$0\" \"$1\"")), "other\n", "a stick wakes no other disk");
    list(r#""hotplug":false"#);
    mounts("UUID=AB-2 /data vfat defaults 0 2");
    assert_eq!(out(&s.run("\"$0\" \"$1\"")), "other\n");
}

#[test]
fn no_other_program_sees_its_mounts_and_they_go_with_it() {
    let Some(s) = Sandbox::new("btrfs", "@") else { return };
    // (a computer's mounts are shared with a namespace that is made from them, unlike the sandbox's own.) A disk is mounted at /mnt, too
    let shared = "/usr/bin/mount --make-rshared / && grep -q ' / [^ ]* shared:' /proc/self/mountinfo && mkdir /run/other \\
&& /usr/bin/mount -t tmpfs none /mnt && /usr/bin/mount -t tmpfs none /run/other || exit 8";
    // while it looks: what it has mounted itself, what the rest of the computer has, and what is left here of a mount that goes there
    s.stub(
        "mount",
        &format!(
            "for to; do :; done; /usr/bin/mount --bind /computer/fs \"$to\"; cat /proc/self/mounts > /computer/said/inside
cat /proc/1/mounts > /computer/said/outside; {PID}; {}
cat /proc/self/mounts > /computer/said/later; : > /computer/said/ready; sleep 60",
            until("[ -e /computer/said/unmounted ]")
        ),
    );
    let started = Instant::now();
    let o = s.run(&format!(
        "{shared}; \"$0\" \"$1\" > /computer/said/answer & {}; /usr/bin/umount /run/other; : > /computer/said/unmounted
{}; kill -9 $!; wait; {}; cat /proc/self/mounts; ls /run /mnt; echo gone",
        until("[ -s /computer/said/pid ]"),
        until("[ -e /computer/said/ready ]"),
        gone()
    ));
    let (inside, outside, later) = (s.said("inside"), s.said("outside"), s.said("later"));
    assert!(inside.contains("/mnt/labyrinth-hibernation.") && inside.contains(" /run/other "), "{inside}{}", err(&o));
    assert!(!outside.contains("labyrinth-hibernation"), "{outside}");
    assert_eq!(outside.lines().filter(|l| l.contains(" /mnt ")).count(), 1, "nothing is on top of that disk: {outside}");
    assert!(later.contains("/mnt/labyrinth-hibernation.") && !later.contains(" /run/other "), "no disk stays busy because of it: {later}");
    // killed halfway: all that it started ends with it, and nothing is mounted afterwards
    assert_eq!(s.said("answer"), "");
    assert!(out(&o).ends_with("gone\n") && !out(&o).contains("labyrinth-hibernation"), "{}{}", out(&o), err(&o));
    assert!(started.elapsed() < Duration::from_secs(40), "{:?}", started.elapsed());
}

#[test]
fn two_at_once_do_not_disturb_each_other() {
    let Some(s) = Sandbox::new("btrfs", "@") else { return };
    // each of them is held in the middle of its look until the other one is there too
    s.stub(
        "mount",
        &format!(
            "for to; do :; done; /usr/bin/mount --bind /computer/fs \"$to\"; mktemp /computer/said/here.XXXXXX >&2; {}",
            until("[ $(ls /computer/said | grep -c here) = 2 ]")
        ),
    );
    let o = s.run("\"$0\" \"$1\" > /computer/said/one & \"$0\" \"$1\" > /computer/said/two; wait; ls /run /mnt | grep labyrinth");
    for name in ["one", "two"] {
        assert!(s.said(name).starts_with("image\n"), "{name}: {:?} {}", s.said(name), err(&o));
    }
    assert_eq!(out(&o), "", "no folder is left");
}

#[test]
fn a_disk_that_hangs_gets_its_answer_in_time() {
    let Some(s) = Sandbox::new("btrfs", "@") else { return };
    s.stub("mount", &format!("{PID}; echo held >&2; sleep 60"));
    let started = Instant::now();
    let mut child = s.start(&format!("\"$0\" \"$1\"; echo $? > /computer/said/code; exec >&- 2>&-; {}; : > /computer/said/gone", gone()));
    // what the desktop does: it reads both until nobody holds the other end any more
    let read = |mut from: Box<dyn std::io::Read + Send>| {
        std::thread::spawn(move || {
            let mut text = String::new();
            from.read_to_string(&mut text).map(|_| text)
        })
    };
    let both = [read(Box::new(child.stdout.take().unwrap())), read(Box::new(child.stderr.take().unwrap()))];
    let [text, errors] = both.map(|t| t.join().unwrap().unwrap());
    let took = started.elapsed();
    child.wait().unwrap();
    assert_eq!((text.as_str(), s.said("code").as_str()), (HUNG, "0\n"));
    assert_eq!(errors, "", "what a program says is not for the desktop");
    assert!((9..30).contains(&took.as_secs()), "{took:?}");
    assert!(std::path::Path::new(&s.dir.p("said/gone")).exists(), "and what it had started is ended");
}

#[test]
fn a_disk_that_hangs_is_met_before_a_mount_of_it() {
    // in the middle of a mount the kernel would hold what every other program needs. The second one is on both disks
    for disks in [&["/computer/hangs/disk"][..], &["/dev/other", "/computer/hangs/disk"]] {
        let Some(s) = Sandbox::new("btrfs", "@") else { return };
        s.stub("blkid", "echo vfat");
        let own = format!(r#"{{"kname":"{}","fstype":"vfat","hotplug":false}}"#, s.disk);
        let other = |d: &&str| format!(r#",{{"kname":"{d}","fstype":"btrfs","uuid":"5A","hotplug":false}}"#);
        s.list(&format!("{own}{}", disks.iter().map(other).collect::<String>()));
        let o = s.run(&format!("{HANGS}; \"$0\" \"$1\""));
        assert_eq!(out(&o), HUNG, "{disks:?}: {}", err(&o));
        assert!(s.said("findmnt").contains(disks[0]) && s.said("mount").is_empty(), "{}{}", s.said("findmnt"), s.said("mount"));
    }
}

#[test]
fn a_disk_that_answers_is_not_kept_busy_by_one_that_hangs() {
    // the system on the disk has its swap on the other one: that is read when nothing is mounted any more
    let Some(s) = Sandbox::new("btrfs", "@") else { return };
    write(&s.dir.p("fs/@/etc/fstab"), "UUID=5A none swap defaults 0 0\n");
    let swap = r#"{"kname":"/computer/hangs/disk","fstype":"swap","uuid":"5A","hotplug":false}"#;
    s.list(&format!(r#"{{"kname":"{}","fstype":"btrfs","hotplug":false}},{swap}"#, s.disk));
    let o = s.run(&format!("{HANGS}; \"$0\" \"$1\""));
    assert_eq!(out(&o), HUNG, "{}", err(&o));
    let to = s.said("mount").trim_end().rsplit_once(' ').map(|(_, to)| to.to_string()).unwrap();
    assert_eq!(s.said("umount"), format!("{to}\n"));
}

#[test]
fn a_caller_that_does_not_want_to_know_how_its_programs_end() {
    // the kernel hands that on to the programs it starts, and to theirs: no exit code of a mount could be read
    let Some(s) = Sandbox::new("btrfs", "@") else { return };
    let o = s.run("exec python3 -c 'import os, signal, sys; signal.signal(signal.SIGCHLD, signal.SIG_IGN); os.execv(sys.argv[1], sys.argv[1:])' \"$0\" \"$1\"");
    assert!(out(&o).starts_with("image\n"), "{}{}", out(&o), err(&o));
}
