//! tests/test_scan_downloads.py, carried over: labyrinth-scan-downloads with stand-ins for heimdalld and notify-send.
mod common;
use common::*;

const SCAN: &str = env!("CARGO_BIN_EXE_labyrinth-scan-downloads");

struct Scan {
    d: TempDir,
    home: String,
    log: String,
    heim: String,
    env: Vec<(String, String)>,
}

impl Scan {
    fn new() -> Scan {
        let d = TempDir::new();
        let dp = d.p("");
        let dp = dp.trim_end_matches('/').to_string();
        let home = d.p("home");
        std::fs::create_dir_all(format!("{home}/Downloads")).unwrap();
        let log = d.p("calls.log");
        // heimdalld: records its arguments, reports one infected file and exits 1 like the real one
        let heim = stub(&dp, "heimdalld", &format!("echo \"heimdalld $*\" >> {log}\necho \"INFECTED /home/u/Downloads/bad.exe: Test.Virus\"\necho \"scanned 2 files in 1s: 1 infected, 0 could not be scanned\"\nexit 1"));
        stub(&dp, "notify-send", &format!("echo \"notify $*\" >> {log}"));
        let env = vec![
            ("PATH".into(), format!("{dp}:/usr/bin:/bin")),
            ("HOME".into(), home.clone()),
            ("HEIMDALLD".into(), heim.clone()),
            ("LABYRINTH_RUN_MEDIA".into(), d.p("no-media")),
            ("LABYRINTH_SCAN_SYNC".into(), "1".into()),
        ];
        Scan { d, home, log, heim, env }
    }

    fn calls(&self) -> Vec<String> {
        read(&self.log).lines().map(String::from).collect()
    }

    fn notes(&self) -> Vec<String> {
        self.calls().into_iter().filter(|c| c.starts_with("notify")).collect()
    }
}

#[test]
fn a_find_is_notified_once() {
    let s = Scan::new();
    let r = run(SCAN, &[], &s.env);
    assert_eq!(code(&r), 1);
    let notes = s.notes();
    assert_eq!(notes.len(), 1);
    assert!(notes[0].contains("Possible malware found"));
    assert!(notes[0].contains("bad.exe"));
    run(SCAN, &[], &s.env); // the same file again: no second notification
    assert_eq!(s.notes().len(), 1);
}

#[test]
fn a_file_clamav_did_not_scan_in_full_is_logged_not_notified() {
    let s = Scan::new();
    let d = s.d.p("");
    let heim = stub(
        d.trim_end_matches('/'),
        "heimdalld-big",
        "echo \"INFECTED /home/u/Downloads/big.iso: Heuristics.Limits.Exceeded.MaxFileSize\"\necho \"scanned 1 files in 1s: 1 infected, 0 could not be scanned\"\nexit 1",
    );
    let env: Vec<(String, String)> =
        s.env.iter().map(|(k, v)| (k.clone(), if k == "HEIMDALLD" { heim.clone() } else { v.clone() })).collect();
    run(SCAN, &[], &env);
    assert!(s.notes().is_empty(), "no notice for a big file");
    let logged = std::fs::read_to_string(format!("{}/.local/state/labyrinth/scan.log", s.home)).unwrap_or_default();
    assert!(logged.contains("NOT FULLY SCANNED /home/u/Downloads/big.iso: Heuristics.Limits.Exceeded.MaxFileSize"), "{logged}");
}

#[test]
fn arguments_carry_state_exclusions_and_folders() {
    let s = Scan::new();
    let conf = format!("{}/.config/labyrinth", s.home);
    write(&format!("{conf}/scan-exclude"), "# comment\n*.iso\n~/Downloads/big\n");
    let extra = format!("{}/Extra", s.home);
    std::fs::create_dir_all(&extra).unwrap();
    write(&format!("{conf}/scan-folders"), &format!("{extra}\n"));
    run(SCAN, &[], &s.env);
    let args = s.calls().into_iter().find(|c| c.starts_with("heimdalld")).unwrap();
    assert!(args.contains("scan-files --state"));
    assert!(args.contains("--exclude *.iso"));
    assert!(args.contains(&format!("--exclude {}/Downloads/big", s.home)));
    assert!(args.ends_with(&format!("{}/Downloads {extra}", s.home)), "{args}");
}

#[test]
fn the_weekly_full_scan_covers_home_but_caches_and_reports_only() {
    let s = Scan::new();
    let r = run(SCAN, &["--full"], &s.env);
    assert_eq!(code(&r), 1);
    let args = s.calls().into_iter().find(|c| c.starts_with("heimdalld")).unwrap();
    assert!(args.contains("scan-full-state.json"), "its own state: the Downloads scan's is not mixed in");
    assert!(args.contains("--max-mb 100"));
    for e in
        [format!("{}/.cache", s.home), format!("{}/.local/share/Steam", s.home), "[n]ode_modules".into(), "[.]git".into(), "*.iso".into()]
    {
        assert!(args.contains(&format!("--exclude {e}")), "{e}");
    }
    assert!(args.ends_with(&format!(" {}", s.home)), "{args}");
    // the stand-in's find lies outside this home's download places: a warning, nothing moved
    assert!(s.notes().iter().any(|n| n.contains("Possible malware found")));
}

#[test]
fn a_scanner_that_cannot_run_is_quiet() {
    let s = Scan::new();
    let broken = stub(s.d.p("").trim_end_matches('/'), "heimdalld2", "echo \"heimdalld scan-files: ClamAV is not installed\" >&2; exit 2");
    let r = run(SCAN, &[], &with(&s.env, "HEIMDALLD", &broken));
    assert_eq!(code(&r), 0);
    assert!(s.notes().is_empty());
    let log = read(&format!("{}/.local/state/labyrinth/scan.log", s.home));
    assert!(log.contains("scan did not run"));
    let _ = &s.heim;
}

#[test]
fn no_downloads_folder_is_not_an_error() {
    let s = Scan::new();
    std::fs::remove_dir(format!("{}/Downloads", s.home)).unwrap();
    assert_eq!(code(&run(SCAN, &[], &s.env)), 0);
}

// ---- beyond the Python tests

#[test]
fn a_scanner_that_is_missing_is_logged_as_python_said_it() {
    let s = Scan::new();
    let r = run(SCAN, &[], &with(&s.env, "HEIMDALLD", "no-such-heimdalld"));
    assert_eq!(code(&r), 0);
    let log = read(&format!("{}/.local/state/labyrinth/scan.log", s.home));
    assert!(log.contains("scan did not run: [Errno 2] No such file or directory: 'no-such-heimdalld'"), "{log}");
}

#[test]
fn a_home_it_cannot_write_in_stops_it_with_the_error_after_its_name() {
    // in the login screen's greeter (home /) it said "the Python script stopped here with a traceback" (LAB-159); a home that
    // is a file stops it at the same place, as root too
    let s = Scan::new();
    let home = s.d.p("a-file");
    write(&home, "");
    let r = run(SCAN, &["--full"], &with(&s.env, "HOME", &home));
    assert_eq!(code(&r), 1);
    assert_eq!(err(&r), format!("labyrinth-scan-downloads: unexpected error: [Errno 20] Not a directory: '{home}/.local'\n"));
}

#[test]
fn the_watcher_scans_a_folder_after_new_files_stop_arriving() {
    let s = Scan::new();
    let mut child = std::process::Command::new(SCAN)
        .arg("--watch")
        .env_clear()
        .envs(s.env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .spawn()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(500));
    std::fs::create_dir_all(format!("{}/Downloads/sub", s.home)).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    write(&format!("{}/Downloads/sub/new.exe", s.home), "x");
    let mut scanned = false;
    for _ in 0..80 {
        std::thread::sleep(std::time::Duration::from_millis(100));
        if s.calls().iter().any(|c| c.starts_with("heimdalld")) {
            scanned = true;
            break;
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    assert!(scanned, "a scan within 8 s of the new file");
    let args = s.calls().into_iter().find(|c| c.starts_with("heimdalld")).unwrap();
    assert!(args.ends_with(&format!(" {}/Downloads", s.home)), "the watched place, not the sub-folder: {args}");
    let log = read(&format!("{}/.local/state/labyrinth/scan.log", s.home));
    assert!(log.contains("watching 1 folder(s) for new files"), "{log}");
}

/// A scan that finds one file of ours it is not certain of, with Limbo, polkit's file for the command and a pkexec that does `asked`
/// there; the notices are answered with the first button whose word is in `answers`. The file, and the environment.
fn unsure(s: &Scan, name: &str, answers: &str, asked: &str) -> (String, Vec<(String, String)>) {
    let dp = s.d.p("").trim_end_matches('/').to_string();
    let file = format!("{}/Downloads/{name}", s.home);
    write(&file, "not known to anybody");
    let heim = stub(&dp, "heimdalld-unsure", &format!("echo \"INFECTED {file}: PUA.Test.Odd-1\"\nexit 1"));
    stub(&dp, "limbo", "exit 0");
    stub(&dp, "pkexec", &format!("echo \"pkexec $*\" >> {}\n{asked}", s.log));
    stub(&dp, "xdg-open", &format!("echo \"open $*\" >> {}", s.log));
    let answer = format!("for a in {answers}; do case \"$*\" in *\"-A $a=\"*) echo $a; exit;; esac; done");
    stub(&dp, "notify-send", &format!("echo \"notify $*\" | tr '\\n' ' ' >> {0}; echo >> {0}\n{answer}", s.log));
    let policy = s.d.p("examine.policy");
    write(&policy, "");
    (file, with(&with(&s.env, "HEIMDALLD", &heim), "LABYRINTH_EXAMINE_POLICY", &policy))
}

fn reports(s: &Scan) -> Vec<String> {
    let dir = format!("{}/.local/state/labyrinth/examined", s.home);
    std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.path().to_string_lossy().into_owned()).collect()).unwrap_or_default()
}

#[test]
fn a_find_it_is_not_certain_of_is_taken_apart_in_limbo_when_asked() {
    use std::os::unix::fs::PermissionsExt;
    let s = Scan::new();
    let (file, env) = unsure(&s, "odd one.exe", "examine open", "echo \"$3\"; echo 'strings: hello'");
    assert_eq!(code(&run(SCAN, &[], &env)), 1);
    assert!(s.notes()[0].contains("-A examine=Examine in Limbo -- Possible malware found odd one.exe"), "{:?}", s.notes());
    assert_eq!(
        s.calls().iter().filter(|c| c.starts_with("pkexec")).collect::<Vec<_>>(),
        [&format!("pkexec /usr/bin/heimdalld examine {file}")]
    );
    let kept = reports(&s);
    assert_eq!(kept.len(), 1);
    assert!(kept[0].ends_with(" odd_one.exe.txt"), "{kept:?}");
    assert_eq!(read(&kept[0]), format!("{file}\nstrings: hello\n"));
    assert_eq!(std::fs::metadata(&kept[0]).unwrap().permissions().mode() & 0o777, 0o600, "only its owner reads it");
    assert!(s.notes()[1].contains("Report ready"), "{:?}", s.notes());
    for _ in 0..50 {
        if s.calls().iter().any(|c| c.starts_with("open")) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(s.calls().contains(&format!("open {}", kept[0])), "{:?}", s.calls());
    assert!(exists(&file), "the file stays where it is");
    run(SCAN, &[], &env);
    assert_eq!(s.notes().len(), 2, "the same file again: not asked twice");
}

#[test]
fn nothing_is_examined_without_the_button_or_the_password() {
    let s = Scan::new();
    let (_, env) = unsure(&s, "a.exe", "none", "exit 0");
    run(SCAN, &[], &env);
    assert!(!s.calls().iter().any(|c| c.starts_with("pkexec")), "{:?}", s.calls());

    let s = Scan::new();
    let (file, env) = unsure(&s, "a.exe", "examine", "exit 126");
    run(SCAN, &[], &env);
    assert_eq!((s.notes().len(), reports(&s).len()), (1, 0), "closing the password box is an answer, not a failure");
    let log = read(&format!("{}/.local/state/labyrinth/scan.log", s.home));
    assert!(log.contains(&format!("not examined {file}: the password was not given")), "{log}");
}

#[test]
fn a_file_limbo_did_not_take_is_said_with_heimdalls_reason() {
    let s = Scan::new();
    let (_, env) =
        unsure(&s, "a.exe", "examine", "echo 'a line of pkexec' >&2; echo 'heimdalld examine: not examined: no image' >&2; exit 1");
    run(SCAN, &[], &env);
    assert!(s.notes()[1].contains("Not examined a.exe not examined: no image"), "{:?}", s.notes());
    assert!(reports(&s).is_empty());
}

#[test]
fn the_button_is_not_offered_where_it_could_not_work() {
    let s = Scan::new();
    let (_, env) = unsure(&s, "a.exe", "examine", "exit 0");
    run(SCAN, &[], &with(&env, "LABYRINTH_EXAMINE_POLICY", "/no/such.policy"));
    assert!(s.notes()[0].contains("Possible malware found") && !s.notes()[0].contains("examine="), "no Heimdall: {:?}", s.notes());

    let s = Scan::new();
    let (file, env) = unsure(&s, "a.exe", "examine", "exit 0");
    std::fs::File::options().write(true).open(&file).unwrap().set_len((64 << 20) + 1).unwrap();
    run(SCAN, &[], &env);
    assert!(s.notes()[0].contains("Possible malware found") && !s.notes()[0].contains("examine="), "too big: {:?}", s.notes());
}

#[test]
fn a_name_that_looks_like_an_option_is_warned_about() {
    let s = Scan::new();
    let (_, env) = unsure(&s, "--version", "none", "exit 0");
    run(SCAN, &[], &with(&env, "LABYRINTH_EXAMINE_POLICY", "/no/such.policy"));
    assert!(s.notes()[0].contains(" -- Possible malware found --version"), "{:?}", s.notes());
}
