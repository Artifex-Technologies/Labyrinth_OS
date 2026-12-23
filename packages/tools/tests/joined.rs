//! `labyrinth-apps joined` (LAB-188): with a stand-in pacman that knows what is installed, and with the real pacman on a made-up
//! system (its own root, database, log and repository in a scratch folder), by the commands Agora runs. The real pacman runs as
//! root of a sandbox that sees everything else read-only (bwrap), or as root in CI's container; elsewhere that test skips itself.
mod common;
use common::*;

const APPS: &str = env!("CARGO_BIN_EXE_labyrinth-apps");
const LIST: &str =
    "# what joined\n\n2026-12-01 notes old-notes reader\n2026-12-02 tool\n2026-12-03 engine: it needs a service\n2026-12-04 viewer\n";

fn joined(env: &[(String, String)]) -> (i32, String, String) {
    let o = run(APPS, &["joined"], env);
    (code(&o), out(&o), err(&o))
}

/// A system with these packages, LIST, and this pacman log (None: no log).
fn world(installed: &str, log: Option<&[u8]>) -> (TempDir, Vec<(String, String)>) {
    let d = TempDir::new();
    std::fs::create_dir_all(d.p("bin")).unwrap();
    let missing = r#"case " $have " in *" $n "*) ;; *) echo "$n"; code=127;; esac"#;
    stub(
        &d.p("bin"),
        "pacman",
        &format!("[ \"$1\" = -T ] || exit 1\nshift\nhave='{installed}' code=0\nfor n; do {missing}; done\nexit $code"),
    );
    write(&d.p("joined"), LIST);
    if let Some(log) = log {
        std::fs::write(d.p("pacman.log"), log).unwrap();
    }
    let env =
        vec![("PATH".into(), d.p("bin")), ("LABYRINTH_JOINED".into(), d.p("joined")), ("LABYRINTH_PACMAN_LOG".into(), d.p("pacman.log"))];
    (d, env)
}

fn listed(installed: &str, log: &[u8]) -> String {
    let (_d, env) = world(installed, Some(log));
    let (rc, out, e) = joined(&env);
    assert_eq!((rc, e.as_str()), (0, ""), "{out}");
    out
}

#[test]
fn it_lists_what_the_system_lacks_and_nobody_removed() {
    assert_eq!(listed("base", b""), "notes\ntool\nviewer\n", "never what has a reason");
    assert_eq!(listed("base notes tool viewer", b""), "");
    assert_eq!(listed("base reader", b""), "tool\nviewer\n", "there under an earlier name");
    // the log: a removal under any name counts, only pacman's own lines and whole names do, and bytes that are not UTF-8 pass
    let log = b"[2026-11-11T10:00:00+0100] [ALPM] installed old-notes (1-1)\n\
        [2026-11-12T10:00:00+0100] [PACMAN] Running 'pacman -Rs tool'\n\
        [2026-11-12T10:00:01+0100] [ALPM] removed old-notes (1-1)\n\
        [2026-11-12T10:00:01+0100] [ALPM] removed tool-extra (1-1)\n\
        [2026-11-12T10:00:02+0100] [ALPM-SCRIPTLET] removed tool (1-1)\n\
        [2026-11-12T10:00:02+0100] [ALPM-SCRIPTLET] caf\xe9 \xff\n\
        [2026-11-12T10:00:03+0100] [ALPM] removed viewer (1-1)\n";
    assert_eq!(listed("base", log), "tool\n");
    // the last line counts: what came again and went without a removal went with a rollback
    let again = [&log[..], b"[2026-12-05T10:00:00+0100] [ALPM] installed viewer (2-1)\n"].concat();
    assert_eq!(listed("base", &again), "tool\nviewer\n");
}

#[test]
fn when_it_cannot_tell_it_lists_nothing_and_says_why() {
    let (d, env) = world("base", None);
    let (rc, out, e) = joined(&env);
    assert_eq!((rc, out.as_str()), (2, ""), "{e}");
    assert!(e.starts_with(&format!("error: cannot read {}", d.p("pacman.log"))) && e.contains("removed here"), "{e}");
    // with nothing lacking the log is not needed
    let (_d, env) = world("base notes tool viewer", None);
    assert_eq!(joined(&env), (0, String::new(), String::new()));
    // no list, no pacman, a pacman that fails
    let (d, env) = world("base", Some(b""));
    for broken in [with(&env, "LABYRINTH_JOINED", &d.p("nothing")), with(&env, "PATH", &d.p("nothing"))] {
        let (rc, out, e) = joined(&broken);
        assert_eq!((rc, out.as_str()), (2, ""), "{e}");
        assert!(e.starts_with("error: cannot "), "{e}");
    }
    stub(&d.p("bin"), "pacman", "echo 'error: failed to initialize alpm library' >&2; exit 255");
    let (rc, out, e) = joined(&env);
    assert_eq!((rc, out.as_str()), (2, ""), "{e}");
    assert!(e.contains("alpm library"), "{e}");
}

/// A made-up system for the real pacman: bin/pacman in its folder runs it there. None where it cannot run.
fn made_up_system() -> Option<(TempDir, Vec<(String, String)>)> {
    let d = TempDir::new();
    let w = d.0.display();
    for dir in ["bin", "repo", "hooks", "gnupg", "cache", "root/var/lib/pacman", "root/var/log"] {
        std::fs::create_dir_all(d.p(dir)).unwrap();
    }
    let conf = format!(
        "[options]\nRootDir = {w}/root/\nDBPath = {w}/root/var/lib/pacman/\nLogFile = {w}/root/var/log/pacman.log\n\
         CacheDir = {w}/cache/\nHookDir = {w}/hooks/\nGPGDir = {w}/gnupg/\nArchitecture = auto\nSigLevel = Never\n\
         [made-up]\nServer = file://{w}/repo\n"
    );
    write(&d.p("pacman.conf"), &conf);
    // SAFETY: geteuid has no preconditions
    let sandbox = if unsafe { libc::geteuid() } == 0 {
        String::new()
    } else {
        format!("bwrap --unshare-all --uid 0 --gid 0 --ro-bind / / --dev /dev --proc /proc --bind {w} {w} ")
    };
    let env = vec![
        ("PATH".to_string(), format!("{w}/bin:/usr/bin")),
        ("LABYRINTH_JOINED".into(), d.p("root/usr/share/labyrinth/joined")),
        ("LABYRINTH_PACMAN_LOG".into(), d.p("root/var/log/pacman.log")),
    ];
    let works = code(&run("sh", &["-c", &format!("exec {sandbox}/usr/bin/true")], &env)) == 0;
    stub(&d.p("bin"), "pacman", &format!("exec {sandbox}/usr/bin/pacman --config {w}/pacman.conf \"$@\""));
    (works && exists("/usr/bin/pacman") && exists("/usr/bin/repo-add")).then_some((d, env))
}

/// A package with one file (`path`, `text`) in the made-up repository.
fn package(d: &TempDir, name: &str, version: &str, more: &str, path: &str, text: &str) {
    let dir = d.p(&format!("build/{name}-{version}"));
    write(&format!("{dir}/{path}"), text);
    let info = format!("pkgname = {name}\npkgver = {version}\npkgdesc = {name}\nbuilddate = 1\nsize = 1\narch = any\n{more}");
    write(&format!("{dir}/.PKGINFO"), &info);
    let file = d.p(&format!("repo/{name}-{version}-any.pkg.tar.gz"));
    let env = [("PATH".to_string(), "/usr/bin".to_string())];
    let o = run("bsdtar", &["--uid", "0", "--gid", "0", "-C", &dir, "-czf", &file, ".PKGINFO", "usr"], &env);
    assert_eq!(code(&o), 0, "{}", err(&o));
    let db = d.p("repo/made-up.db.tar.gz");
    let o = run("repo-add", &["-q", &db, &file], &env);
    assert_eq!(code(&o), 0, "{}", err(&o));
    // each package makes the database a second newer: pacman compares whole seconds, and this runs within one
    let newer = std::time::Duration::from_secs(std::fs::read_dir(d.p("repo")).unwrap().count() as u64);
    std::fs::File::open(&db).unwrap().set_modified(std::time::SystemTime::now() + newer).unwrap();
}

/// Yggdrasil's Agora runs these: the update (yay's own pacman call), `labyrinth-apps joined`, and one install of what it
/// printed. An older system gets what joined the base system after it, once: what the owner removes stays away.
#[test]
fn the_real_pacman_brings_what_joined_and_never_what_was_removed() {
    let Some((d, env)) = made_up_system() else {
        eprintln!("skipped: no pacman, or no sandbox to run it in");
        return;
    };
    let pacman = |args: &[&str]| {
        let o = run(&d.p("bin/pacman"), args, &env);
        assert_eq!(code(&o), 0, "pacman {args:?}: {}{}", out(&o), err(&o));
        out(&o)
    };
    let copy = |from: &str, to: &str| {
        let _ = std::fs::remove_dir_all(d.p(to));
        assert_eq!(code(&run("cp", &["-a", &d.p(from), &d.p(to)], &[("PATH".into(), "/usr/bin".into())])), 0);
    };
    let system = |version: &str, path: &str| package(&d, "system", version, "", path, LIST);

    // the old system, from before any of the list, with the notes app under its first name
    system("1-1", "usr/share/system");
    package(&d, "reader", "1-1", "", "usr/share/reader", "");
    pacman(&["-Syu", "--noconfirm", "system", "reader"]);
    let (rc, out, _) = joined(&env);
    assert_eq!((rc, out.as_str()), (2, ""), "no list yet");

    // the update brings the list; the notes app came as the replacement of its earlier name
    system("2-1", "usr/share/labyrinth/joined");
    package(&d, "notes", "2-1", "replaces = reader\nconflict = reader\nprovides = reader\n", "usr/share/notes", "");
    for name in ["tool", "engine", "viewer"] {
        package(&d, name, "1-1", "", &format!("usr/share/{name}"), "");
    }
    pacman(&["-Syu", "--noconfirm"]);
    assert_eq!(joined(&env), (0, "tool\nviewer\n".into(), String::new()));
    copy("root/usr", "snapshot-usr");
    copy("root/var/lib", "snapshot-lib");
    pacman(&["-S", "--needed", "--noconfirm", "tool", "viewer"]);
    assert_eq!(joined(&env), (0, String::new(), String::new()));
    assert_eq!(pacman(&["-Qqe"]), "notes\nsystem\ntool\nviewer\n", "asked for by name, so no clean-up takes them");

    // a rollback to before them (the log stays, on its own subvolume): nobody removed them
    copy("snapshot-usr", "root/usr");
    copy("snapshot-lib", "root/var/lib");
    assert_eq!(pacman(&["-Qq"]), "notes\nsystem\n");
    assert_eq!(joined(&env), (0, "tool\nviewer\n".into(), String::new()));
    pacman(&["-S", "--needed", "--noconfirm", "tool", "viewer"]);

    // one is removed: the next update leaves it away
    pacman(&["-Rs", "--noconfirm", "viewer"]);
    system("3-1", "usr/share/labyrinth/joined");
    pacman(&["-Syu", "--noconfirm"]);
    assert_eq!(joined(&env), (0, String::new(), String::new()));
    assert_eq!(pacman(&["-Q"]), "notes 2-1\nsystem 3-1\ntool 1-1\n");
}
