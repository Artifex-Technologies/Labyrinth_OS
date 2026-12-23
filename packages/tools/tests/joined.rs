//! `labyrinth-apps joined` (LAB-188): with a stand-in pacman that knows what is installed, and with the real pacman on a made-up
//! system (its own root, database, log and repository in a scratch folder), by the commands Agora runs. The real pacman runs as
//! root of a sandbox that sees everything else read-only (bwrap), or as root in CI's container; elsewhere that test skips itself.
mod common;
use common::*;

const APPS: &str = env!("CARGO_BIN_EXE_labyrinth-apps");
const LIST: &str =
    "# what joined\n\n2026-12-01 notes old-notes reader\n2026-12-02 tool\n2026-12-03 engine: it needs a service\n2026-12-04 viewer\n";
/// What every install has had since 1.0.0.
const FIRST: &str = "# since 1.0.0\nbase\nshell\n";

fn joined(env: &[(String, String)]) -> (i32, String, String) {
    let o = run(APPS, &["joined"], env);
    (code(&o), out(&o), err(&o))
}

/// A system with these packages, LIST, FIRST and this pacman log (None: no log). Its pacman says what `comes` was told an install
/// brings, and its pacman-conf what the files IgnorePkg and IgnoreGroup hold.
fn world(installed: &str, log: Option<&[u8]>) -> (TempDir, Vec<(String, String)>) {
    let d = TempDir::new();
    let w = d.0.display();
    std::fs::create_dir_all(d.p("bin")).unwrap();
    let missing = r#"case " $have " in *" $n "*) ;; *) echo "$n"; code=127;; esac"#;
    let brings =
        format!(r#"if [ -e {w}/comes/$n ]; then all="$all {w}/comes/$n"; else echo "error: target not found: $n" >&2; code=1; fi"#);
    stub(
        &d.p("bin"),
        "pacman",
        &format!(
            "echo \"$1\" >> {w}/asked\nhave='{installed}' code=0 all=\n\
             if [ \"$1\" = -T ]; then shift; for n; do {missing}; done; exit $code; fi\n\
             [ \"$1 $2 $3 $4 $5 $6\" = '-S --needed --print --print-format %n|%R|%G|%D|%P --' ] || exit 1\n\
             shift 6; for n; do {brings}; done; [ $code = 0 ] && /bin/cat $all; exit $code"
        ),
    );
    stub(&d.p("bin"), "pacman-conf", &format!("[ ! -e {w}/$1 ] || /bin/cat {w}/$1"));
    write(&d.p("joined"), LIST);
    write(&d.p("first"), FIRST);
    for name in ["notes", "tool", "viewer"] {
        comes(&d, &format!("{name}||||"));
    }
    if let Some(log) = log {
        std::fs::write(d.p("pacman.log"), log).unwrap();
    }
    let env = vec![
        ("PATH".into(), d.p("bin")),
        ("LABYRINTH_JOINED".into(), d.p("joined")),
        ("LABYRINTH_FIRST_PACKAGES".into(), d.p("first")),
        ("LABYRINTH_PACMAN_LOG".into(), d.p("pacman.log")),
    ];
    (d, env)
}

/// What installing the first of these packages brings, as pacman prints it: a package a line, NAME|REPLACES|GROUPS|NEEDS|PROVIDES.
fn comes(d: &TempDir, packages: &str) {
    write(&d.p(&format!("comes/{}", packages.split('|').next().unwrap())), &format!("{packages}\n"));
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

/// A removal, and a part of the base that is not here, count for everything an install would bring, not only for its own name.
#[test]
fn what_would_come_along_counts_too() {
    let log = b"[2026-12-05T10:00:00+0100] [ALPM] removed lib (1-1)\n[2026-12-05T10:00:00+0100] [ALPM] removed old-core (1-1)\n\
        [2026-12-06T10:00:00+0100] [ALPM] removed back (1-1)\n[2026-12-07T10:00:00+0100] [ALPM] installed back (1-1)\n";
    let (d, env) = world("base shell", Some(log));
    // through another package, and by what it provides
    comes(&d, "tool|||middle>=2|\nmiddle|||liblib.so=1-64|\nlib||||liblib.so=1-64 other");
    comes(&d, "viewer|||new-lib back|\nnew-lib||||\nback||||");
    assert_eq!(joined(&env), (0, "notes\nviewer\n".into(), "tool is left out: it needs lib, which was removed here\n".into()));
    assert_eq!(
        read(&d.p("asked")).matches("-S").count(),
        2,
        "one question for all, one for the rest: each makes pacman read all its lists"
    );
    // under the name it had before, which the package takes over
    comes(&d, "tool|||core|\ncore|old-core<2|||");
    assert_eq!(joined(&env), (0, "notes\nviewer\n".into(), "tool is left out: it needs core, which was removed here\n".into()));
    // a newer version of what is here (or of what has the name it takes over) is no return, and who needs what is here gets it there
    let (d, env) = world("base shell lib java", Some(log));
    comes(&d, "tool|||lib>=2 core|\nlib||||\ncore|shell|||");
    comes(&d, "viewer|||java|");
    comes(&d, "notes|||old-core|\nold-core||||java");
    assert_eq!(joined(&env), (0, "tool\nviewer\n".into(), "notes is left out: it needs old-core, which was removed here\n".into()));

    // a system set up without a part that every install has had since 1.0.0
    let (d, env) = world("base plasma", Some(b""));
    comes(&d, "tool|||new-shell|\nnew-shell|shell|||");
    comes(&d, "viewer|||shell|\nshell||||");
    let without = |what| format!("is left out: it needs {what}, which this system does without\n");
    assert_eq!(joined(&env), (0, "notes\n".into(), format!("tool {}viewer {}", without("new-shell"), without("shell"))));
    // such a part under a name it got later: it did not join later, so it is not new here either
    write(&d.p("first"), "base\nshell\nreader\n");
    assert_eq!(joined(&env).1, "");
}

/// The owner's own no in /etc/pacman.conf, and what pacman cannot install.
#[test]
fn what_pacman_is_told_to_ignore_and_what_it_cannot_find_are_left_out() {
    let (d, env) = world("base", Some(b""));
    write(&d.p("IgnorePkg"), "linux*\nto?l\n");
    comes(&d, "viewer|||tool|");
    let ignored = "is in IgnorePkg or IgnoreGroup in /etc/pacman.conf\n";
    let both = format!("tool is left out: it {ignored}viewer is left out: it needs tool, which {ignored}");
    assert_eq!(joined(&env), (0, "notes\n".into(), both));
    write(&d.p("IgnorePkg"), "");
    write(&d.p("IgnoreGroup"), "games\n");
    comes(&d, "viewer||media games|lib|\nlib||games||");
    comes(&d, "tool|||lib|\nlib||games||");
    assert_eq!(
        joined(&env),
        (0, "notes\ntool\n".into(), format!("viewer is left out: it {ignored}")),
        "its own word, pacman's for the rest"
    );
    std::fs::remove_file(d.p("comes/notes")).unwrap();
    std::fs::remove_file(d.p("comes/viewer")).unwrap();
    let gone = |n| format!("{n} is left out: error: target not found: {n}\n");
    assert_eq!(joined(&env), (0, "tool\n".into(), gone("notes") + &gone("viewer")));
    // anything else pacman says no to: it is asked about each alone
    let pacman = read(&d.p("bin/pacman"))
        .replace("[ $code = 0 ]", "case \" $* \" in *' tool '*) echo 'error: no way (reasons)' >&2; exit 1;; esac; [ $code = 0 ]");
    stub(&d.p("bin"), "pacman", pacman.strip_prefix("#!/bin/sh\n").unwrap());
    comes(&d, "notes||||");
    comes(&d, "viewer||||");
    write(&d.p("IgnoreGroup"), "");
    assert_eq!(joined(&env), (0, "notes\nviewer\n".into(), "tool is left out: error: no way (reasons)\n".into()));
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
    // no list, no list of the first ones, no pacman, a pacman that fails
    let (d, env) = world("base", Some(b""));
    for what in ["LABYRINTH_JOINED", "LABYRINTH_FIRST_PACKAGES", "PATH"] {
        let (rc, out, e) = joined(&with(&env, what, &d.p("nothing")));
        assert_eq!((rc, out.as_str()), (2, ""), "{e}");
        assert!(e.starts_with("error: cannot "), "{e}");
    }
    // something removed is on the way, and nothing says for whom
    let (d, env) = world("base", Some(b"[2026-12-05T10:00:00+0100] [ALPM] removed lib (1-1)\n"));
    comes(&d, "tool||||\nlib||||");
    assert_eq!(joined(&env), (2, String::new(), "error: cannot tell which of these brings lib: notes tool viewer\n".into()));
    stub(&d.p("bin"), "pacman", "echo 'error: failed to initialize alpm library' >&2; exit 255");
    let (rc, out, e) = joined(&env);
    assert_eq!((rc, out.as_str()), (2, ""), "{e}");
    assert!(e.contains("alpm library"), "{e}");
}

/// A made-up system for the real pacman: bin/pacman in its folder runs it there (and bin/pacman-conf reads its settings). None where
/// it cannot run.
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
        ("LABYRINTH_FIRST_PACKAGES".into(), d.p("first")),
        ("LABYRINTH_PACMAN_LOG".into(), d.p("root/var/log/pacman.log")),
    ];
    let works = code(&run("sh", &["-c", &format!("exec {sandbox}/usr/bin/true")], &env)) == 0;
    stub(&d.p("bin"), "pacman", &format!("exec {sandbox}/usr/bin/pacman --config {w}/pacman.conf \"$@\""));
    stub(&d.p("bin"), "pacman-conf", &format!("exec /usr/bin/pacman-conf --config {w}/pacman.conf \"$@\""));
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

/// A folder as it is, in the place of another.
fn copy(d: &TempDir, from: &str, to: &str) {
    let _ = std::fs::remove_dir_all(d.p(to));
    assert_eq!(code(&run("cp", &["-a", &d.p(from), &d.p(to)], &[("PATH".into(), "/usr/bin".into())])), 0);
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
    let system = |version: &str, path: &str| package(&d, "system", version, "", path, LIST);

    // the old system, from before any of the list, with the notes app under its first name
    write(&d.p("first"), "system\nreader\n");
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
    copy(&d, "root/usr", "snapshot-usr");
    copy(&d, "root/var/lib", "snapshot-lib");
    pacman(&["-S", "--needed", "--noconfirm", "tool", "viewer"]);
    assert_eq!(joined(&env), (0, String::new(), String::new()));
    assert_eq!(pacman(&["-Qqe"]), "notes\nsystem\ntool\nviewer\n", "asked for by name, so no clean-up takes them");

    // a rollback to before them (the log stays, on its own subvolume): nobody removed them
    copy(&d, "snapshot-usr", "root/usr");
    copy(&d, "snapshot-lib", "root/var/lib");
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

/// The desktop of the tag v1.0.0 (a session and a bar), and later the compositor, which needs both, among others that joined:
/// what a computer without that desktop is told is new, and what installing that really brings.
#[test]
fn the_real_pacman_brings_no_desktop_that_was_removed_or_never_there() {
    let Some((d, env)) = made_up_system() else {
        eprintln!("skipped: no pacman, or no sandbox to run it in");
        return;
    };
    let pacman = |args: &[&str]| {
        let o = run(&d.p("bin/pacman"), args, &env);
        assert_eq!(code(&o), 0, "pacman {args:?}: {}{}", out(&o), err(&o));
        out(&o)
    };
    let list =
        "2026-12-01 compositor\n2026-12-01 session-base session\n2026-12-02 tool\n2026-12-03 lost\n2026-12-04 viewer\n2026-12-05 font\n";
    write(&d.p("first"), "system\nsession\nbar\n");
    // the repository of then, and of now
    let add = |name: &str, version: &str, more: &str| package(&d, name, version, more, &format!("usr/share/{name}"), "");
    package(&d, "system", "1-1", "", "usr/share/labyrinth/joined", list);
    add("bar", "1-1", "");
    add("plasma", "1-1", "");
    add("codec", "1-1", "");
    add("session", "1-1", "depend = bar\n");
    copy(&d, "repo", "then");
    add("session-base", "2-1", "depend = bar\nreplaces = session\nconflict = session\n");
    add("compositor", "2-1", "depend = session-base\ndepend = bar\n");
    add("tool", "2-1", "");
    add("viewer", "2-1", "depend = codec\n");
    add("font", "2-1", "group = fonts\n");
    copy(&d, "repo", "now");
    let installed_then = |names: &[&str]| {
        copy(&d, "then", "repo");
        for dir in ["root/usr", "root/var/lib/pacman/local", "root/var/lib/pacman/sync"] {
            let _ = std::fs::remove_dir_all(d.p(dir));
        }
        let _ = std::fs::remove_file(d.p("root/var/log/pacman.log"));
        pacman(&[&["-Sy", "--noconfirm", "system"], names].concat());
    };
    let update = || {
        copy(&d, "now", "repo");
        pacman(&["-Syu", "--noconfirm"]);
    };
    // what it prints, and what is installed once Agora has installed that
    let then = || {
        let (rc, names, e) = joined(&env);
        assert_eq!(rc, 0, "{e}");
        if !names.is_empty() {
            pacman(&[&["-S", "--needed", "--noconfirm"], &names.lines().collect::<Vec<_>>()[..]].concat());
        }
        (names, e, pacman(&["-Qq"]))
    };
    let lost = "lost is left out: error: target not found: lost\n";

    // the usual one
    installed_then(&["session"]);
    update();
    let all = "compositor\ntool\nviewer\nfont\n".to_string();
    assert_eq!(then(), (all, lost.into(), "bar\ncodec\ncompositor\nfont\nsession-base\nsystem\ntool\nviewer\n".into()));

    // its owner had removed the desktop, and once a codec, before the update
    installed_then(&["session", "plasma", "codec"]);
    pacman(&["-Rs", "--noconfirm", "session", "codec"]);
    update();
    let why = "compositor is left out: it needs bar, which was removed here\nviewer is left out: it needs codec, which was removed here\n";
    assert_eq!(then(), ("tool\nfont\n".into(), format!("{lost}{why}"), "font\nplasma\nsystem\ntool\n".into()));

    // another system, made into this one by hand, without that desktop; and its owner's no in pacman's settings
    installed_then(&["plasma"]);
    update();
    let conf = read(&d.p("pacman.conf"));
    write(&d.p("pacman.conf"), &conf.replace("[options]\n", "[options]\nIgnorePkg = to*\nIgnoreGroup = fonts\n"));
    let ignored = "is left out: it is in IgnorePkg or IgnoreGroup in /etc/pacman.conf\n";
    let why = format!("compositor is left out: it needs bar, which this system does without\ntool {ignored}font {ignored}");
    assert_eq!(then(), ("viewer\n".into(), format!("{lost}{why}"), "codec\nplasma\nsystem\nviewer\n".into()));
}
