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
             if [ \"$1\" = -Qq ]; then printf '%s\\n' $have; exit; fi\n\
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

/// pacman's log of these commands, each with what it did ("" for a program without a line of its own, a library's user).
fn log_of(commands: &[(&str, &str)]) -> Vec<u8> {
    let mut log = String::new();
    for (command, did) in commands {
        if !command.is_empty() {
            log += &format!("[2026-12-01T10:00:00+0100] [PACMAN] Running '{command}'\n");
        }
        if !did.is_empty() {
            log += "[2026-12-01T10:00:00+0100] [ALPM] transaction started\n";
            did.split(", ").for_each(|d| log += &format!("[2026-12-01T10:00:01+0100] [ALPM] {d} (1-1)\n"));
            log += "[2026-12-01T10:00:01+0100] [ALPM] transaction completed\n";
        }
    }
    log.into_bytes()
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
        [2026-11-12T10:00:00+0100] [ALPM] transaction started\n\
        [2026-11-12T10:00:01+0100] [ALPM] removed old-notes (1-1)\n\
        [2026-11-12T10:00:01+0100] [ALPM] removed tool-extra (1-1)\n\
        [2026-11-12T10:00:02+0100] [ALPM-SCRIPTLET] removed tool (1-1)\n\
        [2026-11-12T10:00:02+0100] [ALPM-SCRIPTLET] caf\xe9 \xff\n\
        [2026-11-12T10:00:03+0100] [ALPM] removed viewer (1-1)\n";
    assert_eq!(listed("base", log), "tool\n");
    // the last line counts: what came again and went without a removal went with a rollback
    let again = [&log[..], &log_of(&[("pacman -S viewer", "installed viewer")])].concat();
    assert_eq!(listed("base", &again), "tool\nviewer\n");
}

/// Its owner's word is what he named: a library that came along with an app and went with it, or with a clean-up of what nothing
/// needs any more (`pacman -Rns $(pacman -Qdtq)` names dozens), was never wanted for itself and never refused.
#[test]
fn what_only_came_along_with_an_app_was_not_refused_when_it_went() {
    let tried = |commands: &[(&str, &str)]| {
        let (d, env) = world("base shell", Some(&log_of(commands)));
        comes(&d, "tool|||lib|\nlib||||");
        let (rc, out, e) = joined(&env);
        assert_eq!(rc, 0, "{e}");
        assert!(out.contains("tool") || e.is_empty() || e == "tool is left out: it needs lib, which was removed here\n", "{e}");
        out.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let app = ("pacman -S --needed --noconfirm app", "installed lib, installed app");
    // the lines before it, and what is new then
    for (commands, new) in [
        (&[app, ("pacman -Rs --noconfirm app", "removed app, removed lib")][..], "notes tool viewer"),
        (&[app, ("pacman -R app", "removed app"), ("pacman -Rns lib other", "removed lib, removed other")], "notes tool viewer"),
        // it was on the image, which names what it brings in the two lists
        (&[("pacman -Rns lib", "removed lib")], "notes tool viewer"),
        // yay names what an AUR app needs, and then marks it; makepkg marks it at once
        (
            &[
                ("pacman -S --config /etc/pacman.conf -- lib", "installed lib"),
                ("pacman -D -q --asdeps --config /etc/pacman.conf -- lib", ""),
                ("pacman -Rns lib", "removed lib"),
            ],
            "notes tool viewer",
        ),
        (&[("pacman -S --asdeps lib", "installed lib"), ("pacman -Rns lib", "removed lib")], "notes tool viewer"),
        // asked for by its name, and removed by its name
        (&[("pacman -S extra/lib", "installed lib"), ("pacman -Rs local/lib", "removed lib")], "notes viewer"),
        (&[("pacman -U /tmp/lib-1-1-x86_64.pkg.tar.zst", "installed lib"), ("pacman -R lib", "removed lib")], "notes viewer"),
        (&[app, ("pacman -D --asexplicit lib", ""), ("pacman -Rs app lib", "removed app, removed lib")], "notes viewer"),
        // refused once, it stays refused when an app brings it and takes it away again
        (
            &[("pacman -S lib", "installed lib"), ("pacman -R lib", "removed lib"), app, ("pacman -Rs app", "removed app, removed lib")],
            "notes viewer",
        ),
        // and no longer once it was asked for by its name, also while it was there with the app
        (
            &[
                ("pacman -S lib", "installed lib"),
                ("pacman -R lib", "removed lib"),
                app,
                ("pacman -S lib", "reinstalled lib"),
                ("pacman -Rs app", "removed app, removed lib"),
            ],
            "notes tool viewer",
        ),
        // a program that says nothing of what it was asked for: only what the lists name counts
        (&[("pacman -S lib", "installed lib"), ("", "removed lib, removed viewer")], "notes tool"),
        (&[("pacman -Rs other", "removed other"), ("", "removed viewer")], "notes tool"),
    ] {
        assert_eq!(tried(commands), new, "{commands:?}");
    }
}

/// A package of the lists is a part of the system, so its removal counts also when it is not named, unless it had only come along
/// with an app that is no part of it and went with that.
#[test]
fn a_part_of_the_base_counts_as_removed_unless_an_app_brought_it_and_took_it_away() {
    let app = ("pacman -S app", "installed tool, installed app");
    for (commands, new) in [
        (&[app, ("pacman -Rs app", "removed app, removed tool")][..], "notes\ntool\nviewer\n"),
        (&[("pacman -Rs tool", "removed tool"), app, ("pacman -Rs app", "removed app, removed tool")], "notes\nviewer\n"),
        (&[app, ("pacman -Rs app tool", "removed app, removed tool")], "notes\nviewer\n"),
        // on the image, or by Agora with its name: it was the system's own
        (&[("pacman -Rcs other", "removed other, removed tool")], "notes\nviewer\n"),
        (&[("pacman -S tool viewer", "installed tool, installed viewer"), ("pacman -Rcs other", "removed tool")], "notes\nviewer\n"),
        // an update brought it for another part: no app did
        (
            &[
                ("pacman -S -u -y --config /etc/pacman.conf --", "upgraded other, installed tool"),
                ("pacman -Rcs lib", "removed other, removed tool, removed lib"),
            ],
            "notes\nviewer\n",
        ),
        // it came with another part of the base and went with that
        (&[("pacman -S viewer", "installed tool, installed viewer"), ("pacman -Rs viewer", "removed viewer, removed tool")], "notes\n"),
        (&[("pacman -S viewer", "installed tool, installed viewer"), ("pacman -Rcs lib", "removed viewer, removed tool")], "notes\n"),
        // it came with an app, and with that gone it stayed for another part and went with that
        (
            &[
                app,
                ("pacman -S viewer", "installed viewer"),
                ("pacman -R app", "removed app"),
                ("pacman -Rs viewer", "removed viewer, removed tool"),
            ],
            "notes\n",
        ),
        // the app came in an update of all, as Labyrinth's own optional parts do
        (
            &[
                ("pacman -Syu --needed app driver", "upgraded other, installed tool, installed app, installed driver"),
                ("pacman -Rs app driver", "removed app, removed driver, removed tool"),
            ],
            "notes\ntool\nviewer\n",
        ),
        (
            &[
                ("pacman -Syu app", "installed tool, installed app"),
                ("pacman -R app", "removed app"),
                ("pacman -Rns -", "removed lib, removed tool"),
            ],
            "notes\ntool\nviewer\n",
        ),
        // the image brought it, and an app from the log's first line took it away
        (&[("pacman -Syu app", "installed app"), ("pacman -Rcs app", "removed app, removed tool")], "notes\nviewer\n"),
        // the app went too, but nobody named it: this took a part of the system away
        (
            &[("pacman -Syu app", "installed tool, installed app"), ("pacman -Rcs lib", "removed app, removed tool, removed lib")],
            "notes\nviewer\n",
        ),
        // the app is still there, so it was not what brought it
        (
            &[("pacman -Syu app", "upgraded other, installed tool, installed app"), ("pacman -Rcs lib", "removed other, removed tool")],
            "notes\nviewer\n",
        ),
        // what yay gets for an app from the AUR it names, and marks it then; what came along with that has no mark
        (
            &[
                ("pacman -S --needed --config /etc/pacman.conf -- labyrinth/viewer", "installed tool, installed viewer"),
                ("pacman -D -q --asdeps --config /etc/pacman.conf -- viewer", ""),
                ("pacman -U --config /etc/pacman.conf -- /a/aurapp-1-1-any.pkg.tar.zst", "installed aurapp"),
                ("pacman -Rs aurapp", "removed aurapp, removed viewer, removed tool"),
            ],
            "notes\ntool\nviewer\n",
        ),
        // makepkg brings what a build needs, marked at once
        (
            &[("pacman -S --asdeps tool viewer", "installed tool, installed viewer"), ("pacman -Rs app", "removed tool")],
            "notes\ntool\nviewer\n",
        ),
    ] {
        assert_eq!(listed("base", &log_of(commands)), new, "{commands:?}");
    }
}

/// The desktop of the tag v1.0.0 had a session and a helper of it, which one package replaces: with the session removed, pacman
/// itself puts that package in the helper's place, and the compositor that needs it is still not wanted.
#[test]
fn what_was_removed_under_an_earlier_name_stays_away_when_pacman_brings_its_successor() {
    let then = |installed: &str, commands: &[(&str, &str)]| {
        let (d, env) = world(installed, Some(&log_of(commands)));
        write(&d.p("joined"), "2026-12-01 compositor\n2026-12-01 session-base session helper\n2026-12-02 safe: comes with compositor\n");
        write(&d.p("first"), "base\nsession\nhelper\n");
        comes(&d, "compositor|||session-base>=2 safe|\nsafe||||");
        joined(&env)
    };
    let removed = ("pacman -Rs session", "removed session");
    let update = ("pacman -Syu", "removed helper, installed session-base");
    let out = "compositor is left out: it needs session-base, which was removed here as session\n";
    assert_eq!(then("base session-base", &[removed, update]), (0, String::new(), out.into()));
    assert_eq!(then("base helper", &[removed]), (0, String::new(), out.into()), "before that update too");
    // the value of an option is no name
    let update = ("pacman -Syu --noconfirm --ignore session", "removed helper, installed session-base");
    assert_eq!(then("base session-base", &[removed, update]), (0, String::new(), out.into()));
    // it came because something else needs it, and nothing was in its place
    let needed = ("pacman -Syu", "installed session-base, upgraded bar");
    assert_eq!(
        then("base session-base", &[("pacman -Rs session helper", "removed session, removed helper"), needed]),
        (0, String::new(), out.into())
    );

    let comes = (0, "compositor\n".to_string(), String::new());
    // nobody removed it: pacman replaced both
    assert_eq!(then("base session-base", &[("pacman -Syu", "removed session, removed helper, installed session-base")]), comes);
    // a rollback undid the removal, which has no line of its own: the session is there, and then replaced
    assert_eq!(then("base session helper", &[removed]), comes);
    assert_eq!(then("base session-base", &[removed, ("pacman -Syu", "removed session, installed session-base")]), comes);
    // its owner has it again, by its new name or by the old one
    for name in ["session-base", "session"] {
        let again = format!("pacman -S {name}");
        assert_eq!(then("base session-base", &[removed, (&again, "installed session-base")]), comes, "{name}");
    }
}

/// A removal, and a part of the base that is not here, count for everything an install would bring, not only for its own name.
#[test]
fn what_would_come_along_counts_too() {
    let log = log_of(&[
        ("pacman -S lib old-core back", "installed lib, installed old-core, installed back"),
        ("pacman -Rs lib old-core back", "removed lib, removed old-core, removed back"),
        ("pacman -S back", "installed back"),
    ]);
    let (d, env) = world("base shell", Some(&log));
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
    assert_eq!(joined(&env), (0, "notes\nviewer\n".into(), "tool is left out: it needs core, which was removed here as old-core\n".into()));
    // a newer version of what is here (or of what has the name it takes over) is no return, and who needs what is here gets it there
    let (d, env) = world("base shell lib java", Some(&log));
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
    let (_, names, e) = joined(&env);
    assert_eq!(names, "");
    assert!(e.starts_with("notes is left out: it was reader before, which this system does without\n"), "{e}");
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
    let (d, env) = world("base", Some(&log_of(&[("pacman -S lib", "installed lib"), ("pacman -R lib", "removed lib")])));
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
        "2026-12-01 compositor\n2026-12-01 session-base session helper\n2026-12-02 tool\n2026-12-03 lost\n2026-12-04 viewer\n2026-12-05 font\n";
    write(&d.p("first"), "system\nsession\nhelper\nbar\n");
    // the repository of then, and of now
    let add = |name: &str, version: &str, more: &str| package(&d, name, version, more, &format!("usr/share/{name}"), "");
    package(&d, "system", "1-1", "", "usr/share/labyrinth/joined", list);
    add("bar", "1-1", "");
    add("plasma", "1-1", "");
    add("codec", "1-1", "");
    add("app", "1-1", "depend = codec\n");
    add("helper", "1-1", "");
    add("session", "1-1", "depend = bar\n");
    copy(&d, "repo", "then");
    add("session-base", "2-1", "depend = bar\nreplaces = session\nreplaces = helper\nconflict = session\nconflict = helper\n");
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

    // the usual one, where an app was tried that needs what a new one needs too
    installed_then(&["session", "helper"]);
    pacman(&["-S", "--needed", "--noconfirm", "app"]);
    pacman(&["-Rs", "--noconfirm", "app"]);
    update();
    let all = "compositor\ntool\nviewer\nfont\n".to_string();
    assert_eq!(then(), (all, lost.into(), "bar\ncodec\ncompositor\nfont\nsession-base\nsystem\ntool\nviewer\n".into()));

    // its owner had removed the desktop, and once a codec, before the update
    installed_then(&["session", "plasma", "codec"]);
    pacman(&["-Rs", "--noconfirm", "session", "codec"]);
    update();
    let why = "compositor is left out: it needs bar, which was removed here\nviewer is left out: it needs codec, which was removed here\n";
    assert_eq!(then(), ("tool\nfont\n".into(), format!("{lost}{why}"), "font\nplasma\nsystem\ntool\n".into()));

    // its owner had removed only the session: pacman itself puts its successor in the helper's place
    installed_then(&["session", "helper", "bar"]);
    pacman(&["-Rs", "--noconfirm", "session"]);
    update();
    let why = "compositor is left out: it needs session-base, which was removed here as session\n";
    let left = "bar\ncodec\nfont\nsession-base\nsystem\ntool\nviewer\n";
    assert_eq!(then(), ("tool\nviewer\nfont\n".into(), format!("{lost}{why}"), left.into()));

    // another system, made into this one by hand, without that desktop; and its owner's no in pacman's settings
    installed_then(&["plasma"]);
    update();
    let conf = read(&d.p("pacman.conf"));
    write(&d.p("pacman.conf"), &conf.replace("[options]\n", "[options]\nIgnorePkg = to*\nIgnoreGroup = fonts\n"));
    let ignored = "is left out: it is in IgnorePkg or IgnoreGroup in /etc/pacman.conf\n";
    let why = format!("compositor is left out: it needs bar, which this system does without\ntool {ignored}font {ignored}");
    let never = "session-base is left out: it was session before, which this system does without\n";
    assert_eq!(then(), ("viewer\n".into(), format!("{never}{lost}{why}"), "codec\nplasma\nsystem\nviewer\n".into()));
}
