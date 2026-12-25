//! labyrinth-kernel-modules run as a program: its help, a wrong call, its commands without root, which return before anything is
//! read, and, where bubblewrap can make a sandbox, its commands as root of a made-up system (what they do in every other case is
//! tested in src/kernel_modules/tests.rs).

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_labyrinth-kernel-modules");
const DOC: &str = include_str!("../src/doc/labyrinth-kernel-modules.txt");

#[test]
fn help_and_a_wrong_call() {
    for a in ["-h", "--help"] {
        let o = Command::new(BIN).arg(a).env_clear().output().unwrap();
        assert_eq!((o.status.code(), String::from_utf8(o.stdout).unwrap().as_str()), (Some(0), DOC), "{a}");
    }
    for args in [&[][..], &["remove"], &["save", "now"]] {
        let o = Command::new(BIN).args(args).env_clear().output().unwrap();
        assert_eq!((o.status.code(), String::from_utf8(o.stderr).unwrap().as_str()), (Some(2), DOC), "{args:?}");
        assert!(o.stdout.is_empty(), "{args:?}");
    }
}

#[test]
fn its_hooks_and_its_units_name_commands_it_has() {
    // SAFETY: geteuid has no preconditions
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipped: as root they would act on this computer");
        return;
    }
    let mut named = vec![];
    let units = ["", "-restore"].map(|which| format!("units/system/labyrinth-kernel-modules{which}.service").into());
    let hooks = std::fs::read_dir("hooks").unwrap().map(|e| e.unwrap().path());
    for file in hooks.filter(|p| p.to_string_lossy().contains("-labyrinth-kernel-modules-")).chain(units) {
        let text = std::fs::read_to_string(&file).unwrap();
        named.extend(text.lines().filter_map(|l| Some(l.split_once("/usr/bin/labyrinth-kernel-modules ")?.1.to_string())));
    }
    named.sort();
    assert_eq!(named, ["clean", "index", "restore", "save", "sign", "start"]);
    for command in named {
        let o = Command::new(BIN).arg(&command).env_clear().output().unwrap();
        let said = String::from_utf8(o.stderr).unwrap();
        assert_eq!((o.status.code(), said.as_str()), (Some(1), "labyrinth-kernel-modules: needs root: run it with run0\n"), "{command}");
    }
}

/// Where the sandbox's system is mounted.
#[derive(Clone, Copy, PartialEq)]
enum Seen {
    /// as the computer's own
    Running,
    /// the same, but /usr/lib/modules is on an overlay
    Overlay,
    /// the same, but without /proc
    NoProc,
    /// in a folder of the computer's, entered with chroot
    Chroot,
}

/// A made-up system in the folder DIR: `modules`, `pacman` and `run` are its /usr/lib/modules, /var/lib/pacman and /run.
struct Sandbox {
    dir: PathBuf,
    version: String,
}

impl Sandbox {
    /// None where bubblewrap is missing or may not make one (CI's container).
    fn new(name: &str) -> Option<Sandbox> {
        let trial = Command::new("bwrap").args("--unshare-all --uid 0 --gid 0 --ro-bind / / --proc /proc true".split(' ')).output();
        if !trial.is_ok_and(|o| o.status.success()) {
            eprintln!("skipped: bubblewrap cannot make a sandbox here");
            return None;
        }
        let dir = std::env::temp_dir().join(format!("labyrinth-kernel-modules-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["modules", "pacman/local", "run"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        // the kernel that runs is the computer's: a sandbox cannot give it another version
        let version = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap().trim().to_string();
        Some(Sandbox { dir, version })
    }

    /// Kernel VERSION installed, with one module.
    fn install(&self, version: &str) {
        let dir = self.dir.join("modules").join(version);
        std::fs::create_dir_all(dir.join("kernel")).unwrap();
        let files = [
            ("pkgbase", "linux-made-up\n"),
            ("vmlinuz", version),
            ("modules.order", "kernel/loop.ko\n"),
            ("modules.dep", "kernel/loop.ko.zst:\n"),
            ("kernel/loop.ko.zst", "a driver"),
        ];
        let package = self.dir.join(format!("pacman/local/linux-made-up-{version}"));
        std::fs::create_dir_all(&package).unwrap();
        let mut list = "%FILES%\n".to_string();
        for (name, text) in files {
            std::fs::write(dir.join(name), text).unwrap();
            list += &format!("usr/lib/modules/{version}/{name}\n");
        }
        std::fs::write(package.join("files"), list).unwrap();
    }

    /// The running kernel updated to another version: its folder is gone.
    fn update(&self) {
        std::fs::remove_dir_all(self.dir.join("modules").join(&self.version)).unwrap();
        std::fs::remove_dir_all(self.dir.join(format!("pacman/local/linux-made-up-{}", self.version))).unwrap();
        self.install("99.0-next");
    }

    /// COMMAND as root there, given the running version's folder as pacman's hooks are, with a umask that hides new files: how
    /// it ended and what it said.
    fn run(&self, command: &str, seen: Seen) -> (Option<i32>, String, String) {
        let program = Path::new(BIN);
        let (own, at) = (|d: &str| self.dir.join(d), if seen == Seen::Chroot { "/other" } else { "" });
        let mut c = Command::new("bwrap");
        c.args("--unshare-all --die-with-parent --uid 0 --gid 0 --clearenv --setenv PATH /usr/bin".split(' '));
        if seen == Seen::Chroot {
            c.args("--cap-add CAP_SYS_CHROOT --ro-bind /usr /usr --symlink usr/lib /lib --symlink usr/lib /lib64 --proc /proc".split(' '));
        } else {
            // the first process of the sandbox, as systemd is the computer's
            c.arg("--as-pid-1");
        }
        c.args(["--ro-bind", "/usr", &format!("{at}/usr")]);
        c.args(["--symlink", "usr/lib", &format!("{at}/lib"), "--symlink", "usr/lib", &format!("{at}/lib64")]);
        c.args(["--dir", &format!("{at}/dev"), "--dev-bind", "/dev/null", &format!("{at}/dev/null")]);
        c.arg("--ro-bind").arg(program.parent().unwrap()).arg(format!("{at}/program"));
        if seen == Seen::Overlay {
            c.arg("--overlay-src").arg(own("modules")).args(["--tmp-overlay", "/usr/lib/modules"]);
        } else {
            c.arg("--bind").arg(own("modules")).arg(format!("{at}/usr/lib/modules"));
        }
        c.arg("--bind").arg(own("pacman")).arg(format!("{at}/var/lib/pacman"));
        c.arg("--bind").arg(own("run")).arg(format!("{at}/run"));
        if seen != Seen::NoProc {
            c.args(["--proc", &format!("{at}/proc")]);
        }
        if seen == Seen::Chroot {
            c.args(["/usr/bin/chroot", "/other"]);
        }
        c.arg(format!("/program/{}", program.file_name().unwrap().to_str().unwrap())).arg(command);
        c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        // SAFETY: umask is async-signal-safe
        unsafe {
            c.pre_exec(|| {
                libc::umask(0o077);
                Ok(())
            })
        };
        let mut child = c.spawn().unwrap();
        // a command that does not read its hook's paths may be gone already
        let _ = writeln!(child.stdin.take().unwrap(), "usr/lib/modules/{}/", self.version);
        let Output { status, stdout, stderr } = child.wait_with_output().unwrap();
        (status.code(), String::from_utf8(stdout).unwrap(), String::from_utf8(stderr).unwrap())
    }

    /// What a file of the system says, and its rights.
    fn file(&self, path: &str) -> Option<(String, u32)> {
        let path = self.dir.join(path);
        let text = std::fs::read_to_string(&path).ok()?;
        Some((text, std::fs::metadata(&path).unwrap().permissions().mode() & 0o7777))
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn as_root_an_update_and_the_next_start() {
    let Some(s) = Sandbox::new("update") else { return };
    let quiet = (Some(0), String::new(), String::new());
    s.install(&s.version);
    let kept = format!("modules/{}/labyrinth-kept", s.version);
    let sign = || s.file("run/labyrinth-kernel-replaced");
    // the update: everyone can read what is kept and the sign, whatever the umask of the shell pacman was started from
    assert_eq!(s.run("save", Seen::Running), quiet);
    s.update();
    let said = format!("labyrinth-kernel-modules: the modules of the running kernel ({}) stay until the restart\n", s.version);
    assert_eq!(s.run("restore", Seen::Running), (Some(0), said, String::new()));
    assert_eq!(s.run("index", Seen::Running), quiet);
    assert_eq!(s.file(&format!("{kept}/kernel/loop.ko.zst")).unwrap().0, "a driver");
    let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap();
    assert_eq!(s.file(&format!("{kept}/mark")), Some((format!("{boot}{}\n", s.version), 0o644)));
    let (_, mode) = s.file(&format!("modules/{}/modules.dep", s.version)).unwrap();
    assert_eq!(mode, 0o644, "the index");
    for folder in [kept.clone(), format!("{kept}/kernel")] {
        assert_eq!(std::fs::metadata(s.dir.join(&folder)).unwrap().permissions().mode() & 0o777, 0o755, "{folder}");
    }
    // a system that does not run, and one whose changes go with the restart, are left alone: no sign, nothing said
    for seen in [Seen::Chroot, Seen::NoProc, Seen::Overlay] {
        assert_eq!(s.run("sign", seen), quiet);
        assert_eq!(sign(), None);
    }
    let said = format!("labyrinth-kernel-modules: the running kernel ({}) is not installed any more\n", s.version);
    assert_eq!(s.run("sign", Seen::Running), (Some(0), said, String::new()));
    assert_eq!(sign(), Some((format!("{}\n", s.version), 0o644)));
    // the unit at a start, with the old kernel still there: it needs them
    assert_eq!(s.run("clean", Seen::Running), quiet);
    assert!(s.file(&format!("{kept}/mark")).is_some());
    // what was kept of another kernel goes
    let old = "modules/1.0-old/labyrinth-kept";
    std::fs::create_dir_all(s.dir.join(old)).unwrap();
    std::fs::write(s.dir.join(old).join("mark"), "a start\n1.0-old\n").unwrap();
    let said = "labyrinth-kernel-modules: removed the modules kept of the kernel 1.0-old\n".to_string();
    assert_eq!(s.run("clean", Seen::Running), (Some(0), said, String::new()));
    assert!(!s.dir.join("modules/1.0-old").exists());
}

#[test]
fn as_root_a_failure_never_stops_the_transaction() {
    let Some(s) = Sandbox::new("failure") else { return };
    s.install(&s.version);
    std::fs::remove_file(s.dir.join("modules").join(&s.version).join("modules.dep")).unwrap();
    let (code, out, err) = s.run("save", Seen::Running);
    assert_eq!((code, out.as_str(), err.lines().count()), (Some(0), "", 1), "{err}");
    let begins = format!("labyrinth-kernel-modules: warning: the modules of the kernel {} could not be put aside (", s.version);
    assert!(err.starts_with(&begins), "{err}");
}
