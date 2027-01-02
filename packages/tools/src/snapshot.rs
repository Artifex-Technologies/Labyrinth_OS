//! labyrinth-snapshot: snapper's snapshots from before and after each change of the packages (LAB-212). Two pacman hooks run it, early
//! before the change and late after it. `labyrinth-rollback last-update` and the boot menu's older versions go by the first of the two.
//!
//! It takes the place of snap-pac (3.0.1), which stops pacman when there is a `%` in its command line (each package with an epoch has one
//! in its address), has a shell read that line as root, and says nothing when no snapshot could be taken. What others go by is as it was:
//! the kinds `pre` and `post`, the command line as the description, cut to 72 characters, snapper's clean-up by number, only the
//! configuration `root`, and `SNAP_PAC_SKIP`, by which an install that belongs to an update before it takes none.
//!
//! No snapshot is no reason to stop an update, which can be what repairs it. It is said: in the terminal, in the note for the desktop
//! (`failed`, update_end.rs), and by `labyrinth-rollback last-update`, which would go back further than somebody thinks (`RECORD`).
//!
//! snap-pac stays installed on a system that has it. [labyrinth] is the last repository, so pacman never comes to a `replaces` of ours,
//! and a conflict stops each update that nobody sits in front of ("Remove snap-pac? [y/N]"). `take_over` switches its hooks off, from
//! the package's scriptlet. pacman reads its hooks again after the packages have changed: in that very update snap-pac takes the first
//! snapshot, and nobody the second.

use crate::boot::{at, sync_dir, write_synced};
use crate::first_components::let_go_of;
use crate::rollback::{updates_all, PACMAN_LOCK};
use crate::{kernel_modules, sh, update_end};
use serde_json::{json, Value};
use std::fs;
use std::io::{self, Write};
use std::process::{Command, Stdio};

pub const DOC: &str = include_str!("doc/labyrinth-snapshot.txt");
const PROG: &str = "labyrinth-snapshot";
/// What a person runs when an update had no snapshot.
pub const COMMAND: &str = "run0 labyrinth-snapshot now";
/// What is known of the transaction that is under way, for its end: the pacman, the snapshot's number or why there is none, when it began
/// if it is an update of the whole system, and why the change before it has none (`earlier`).
const STATE: &str = "/run/labyrinth-snapshot.json";
/// The same for a pacman in a chroot, which has the running system's /run.
const STATE_IN_CHROOT: &str = "/run/labyrinth-snapshot-chroot.json";
/// In the system: its last update, which began at `date`, has no snapshot. The next one takes it away, or writes its own. Until that one has
/// changed something it is not sure that there is one, also after a power cut: then this has `before` (what it said before an update
/// without a snapshot) or `next` (one that has its snapshot is under way). `ended` settles it.
pub const RECORD: &str = "/var/lib/labyrinth/update-without-snapshot.json";
/// Where the package's hooks lie.
const HOOKS: &str = "/usr/share/libalpm/hooks";
const CONFIGS: &str = "/etc/conf.d/snapper";
/// snap-pac's hooks, which take snapshots, and what they run.
const THEIRS: [&str; 2] = ["05-snap-pac-pre.hook", "zz-snap-pac-post.hook"];
const THEIR_PROGRAM: &str = "/usr/share/libalpm/scripts/snap-pac";
const THEIR_SETTINGS: &str = "/etc/snap-pac.ini";
/// Its number between its two hooks.
const THEIR_NUMBER: &str = "/tmp/snap-pac-pre_root";
/// The links that `take_over` made, and `DONE` once all of them are there.
const SWITCHED_OFF: &str = "/var/lib/labyrinth/snap-pac-switched-off";
const DONE: &str = "done";

/// Who runs pacman's hook, and where.
struct Around<'a> {
    root: &'a str,
    /// pacman's own folders for hooks (`folders`)
    folders: &'a [String],
    snapper: &'a str,
    /// no snapper service is there to ask
    chroot: bool,
    /// the pacman's process number, and when it began
    pacman: (i32, String),
    /// whether it is still there
    there: fn(&(i32, String)) -> bool,
    /// its command line, as the kernel has it
    line: Vec<u8>,
}

/// `SNAP_PAC_SKIP` with VALUE.
fn skips(value: Option<&str>) -> bool {
    value.is_some_and(|v| ["y", "yes", "true", "1"].contains(&v.to_lowercase().as_str()))
}

/// The longest that a snapshot's description is (characters).
pub const DESCRIPTION_LEN: usize = 72;

/// WORDS as one line of `DESCRIPTION_LEN` at most, for a snapshot's description.
fn description(words: &[u8]) -> String {
    let line: String = String::from_utf8_lossy(words).chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    line.trim().chars().take(DESCRIPTION_LEN).collect()
}

/// Whether snapper has the configuration `root` at ROOT, or half of it: then it fails, and that is said.
fn configured(root: &str) -> bool {
    let text = fs::read_to_string(at(root, CONFIGS)).unwrap_or_default();
    let names = text.lines().rev().find_map(|l| l.trim().strip_prefix("SNAPPER_CONFIGS="));
    let listed = names.is_some_and(|n| n.trim_matches(['"', '\'']).split_whitespace().any(|n| n == "root"));
    listed || sh::exists(&at(root, "/etc/snapper/configs/root"))
}

/// The folders that pacman reads hooks from beside the packages' one, the last one before the others.
fn folders() -> Vec<String> {
    folders_in(&sh::output(&["pacman-conf", "HookDir"]))
}

/// The same from what pacman-conf SAID.
fn folders_in(said: &str) -> Vec<String> {
    let named: Vec<&str> = said.lines().map(|l| l.trim_end_matches('/')).filter(|l| l.starts_with('/')).collect();
    // (the packages' own one can be named as well: before the others that says nothing new, behind them it counts)
    let other: Vec<&str> = named.iter().copied().skip_while(|f| *f == HOOKS).collect();
    match (named.is_empty(), other.is_empty()) {
        (true, _) => vec!["/etc/pacman.d/hooks".into()],
        (_, true) => vec![HOOKS.into()],
        _ => other.into_iter().map(String::from).collect(),
    }
}

/// Whether the file at PATH switches the hook of its name off.
fn is_off(path: &str) -> bool {
    fs::read_link(path).is_ok_and(|to| to.as_os_str() == "/dev/null")
}

/// What a person has in one of the FOLDERS at ROOT in the place of the package's hook NAME.
fn own(root: &str, folders: &[String], name: &str) -> Option<String> {
    folders.iter().rev().map(|f| at(root, &format!("{f}/{name}"))).find(|p| fs::symlink_metadata(p).is_ok())
}

/// Whether pacman runs snap-pac's hook NAME at ROOT.
fn runs(root: &str, folders: &[String], name: &str) -> bool {
    let hook = own(root, folders, name).unwrap_or_else(|| at(root, &format!("{HOOKS}/{name}")));
    sh::exists(&hook) && !is_off(&hook) && sh::exists(&at(root, THEIR_PROGRAM))
}

/// `STATE` for the one who runs this.
fn state_file(a: &Around) -> String {
    at(a.root, if a.chroot { STATE_IN_CHROOT } else { STATE })
}

/// What the file at PATH, a `STATE`, says.
fn state(path: &str) -> Value {
    fs::read(path).ok().and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default()
}

/// Why the last change of the packages at ROOT has no snapshot from before it; None when it has one, or was to have none, or another
/// program took it.
pub fn failed(root: &str) -> Option<String> {
    state(&at(root, STATE))["failed"].as_str().map(String::from)
}

/// `RECORD` at ROOT. One that cannot be read says no more than that it is there.
fn recorded(root: &str) -> Option<Value> {
    let text = fs::read(at(root, RECORD)).ok()?;
    Some(serde_json::from_slice(&text).ok().filter(Value::is_object).unwrap_or_else(|| json!({})))
}

/// When the last update of the system at ROOT began (UTC, as snapper writes it), when it has no snapshot from before it.
pub fn without(root: &str) -> Option<String> {
    let record = recorded(root).filter(|r| r["next"].is_null())?;
    Some(record["date"].as_str().unwrap_or_default().into())
}

/// Said in the terminal, which can be gone: the rest has to be done all the same.
fn say(line: &str) {
    let _ = writeln!(io::stdout(), "{line}");
}

/// What went wrong with the file at PATH is said; nothing else depends on it.
fn told(path: &str, done: io::Result<()>) {
    if let Err(e) = done {
        say(&format!("{PROG}: {path}: {e}"));
    }
}

/// A new snapshot of the KIND with these words and more OPTIONS: its number, or why there is none.
fn create(a: &Around, kind: &str, words: &str, options: &[&str]) -> Result<String, String> {
    let mut snapper = Command::new(a.snapper);
    if a.chroot {
        snapper.arg("--no-dbus");
    }
    snapper.args(["--config", "root", "create", "--print-number", "--cleanup-algorithm", "number", "--type", kind]);
    snapper.args(options).args(["--description", words]).stdin(Stdio::null());
    let out = snapper.output().map_err(|e| format!("{}: {e}", a.snapper))?;
    let said = String::from_utf8_lossy(&out.stderr);
    // (its last word can be where to read on, below the reason)
    let tells = |l: &&str| !l.is_empty() && !l.starts_with("See 'man ");
    let last: Option<String> = said.lines().map(str::trim).rfind(tells).map(|l| l.chars().take(200).collect());
    let number = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !sh::digits(&number) {
        return Err(last.unwrap_or_else(|| format!("snapper failed (exit code {})", out.status.code().unwrap_or(-1))));
    }
    // (it also ends with an error when somebody's plugin does, and the snapshot is there)
    if let Some(last) = last.filter(|_| !out.status.success()) {
        say(&last);
    }
    Ok(number)
}

/// The change under way as the file at PATH has it, a `STATE`.
fn keep(path: &str, state: &Value) {
    told(path, sh::replace_file(path, format!("{state}\n").as_bytes(), 0o600, None));
}

/// `RECORD` at ROOT says WHAT; null: there is none.
fn record(root: &str, what: &Value) {
    let path = at(root, RECORD);
    if what.is_null() {
        return told(&path, sh::rm_f(&path));
    }
    let write = |()| write_synced(&path, format!("{what}\n").as_bytes(), 0o644);
    told(&path, sh::mkdir_p(&at(root, "/var/lib/labyrinth")).and_then(write));
}

/// Whether the update at ROOT that `RECORD` is not sure of had BEGUN to change packages. One that had not is no update.
pub fn ended(root: &str, begun: bool) {
    let Some(was) = recorded(root) else { return };
    let date = json!({ "date": was["date"] });
    if let Some(before) = was.get("before") {
        record(root, if begun { &date } else { before });
    } else if !was["next"].is_null() {
        record(root, if begun { &Value::Null } else { &date });
    }
}

/// Before the packages change. SKIP: no snapshots are wanted for this one.
fn pre(a: &Around, skip: bool) {
    let path = state_file(a);
    let earlier = state(&path)["failed"].clone();
    let line = a.line.split(|b| *b == 0).collect::<Vec<_>>().join(&b' ');
    let update = updates_all(&String::from_utf8_lossy(&line)) == Some(true);
    let theirs = runs(a.root, a.folders, THEIRS[0]);
    if theirs && update && !skip {
        has_one(a.root);
    }
    if skip || theirs || !configured(a.root) {
        // One without belongs to the change before it: what is to be said of that one is still so.
        if !skip || earlier.is_null() {
            told(&path, sh::rm_f(&path));
        }
        return;
    }
    let taken = create(a, "pre", &description(&line), &[]);
    // (whoever ends pacman alone, and not what it runs, has ended this change: what is written now would never be settled)
    if !(a.there)(&a.pacman) {
        return;
    }
    let mut state = json!({ "pacman": a.pacman, "earlier": earlier });
    let date = update.then(|| sh::output(&["date", "-u", "+%F %T"]));
    state["update"] = date.clone().into();
    match &taken {
        Ok(number) => {
            say(&format!("Restore point {number} was made before this change."));
            state["number"] = number.as_str().into();
        }
        Err(why) => {
            say(&format!(
                "Couldn't make a restore point: {why}\nThis continues without one, so you won't be able to go back to before it."
            ));
            state["failed"] = why.as_str().into();
        }
    }
    keep(&path, &state);
    let Some(date) = date else { return };
    // now and not at the end, which a pacman that is killed does not come to
    if taken.is_ok() {
        return has_one(a.root);
    }
    ended(a.root, true);
    record(a.root, &json!({ "date": date, "before": recorded(a.root) }));
}

/// The update under way at ROOT has its snapshot, whoever took it: `RECORD` goes once it has begun.
fn has_one(root: &str) {
    ended(root, true);
    if let Some(mut was) = recorded(root) {
        was["next"] = true.into();
        record(root, &was);
    }
}

/// After the change of the packages NAMES, one a line: the second snapshot, only for this very pacman's first one. (The update that brings
/// this program has none of its own, and one of a pacman that was killed is another's.)
fn post(a: &Around, names: &[u8]) {
    let path = state_file(a);
    let state = state(&path);
    if state["pacman"] != json!(a.pacman) {
        return;
    }
    let Some(number) = state["number"].as_str() else {
        // once more: the disk that had no room for the snapshot can have had none for this either
        if state["update"].is_string() {
            record(a.root, &json!({ "date": state["update"] }));
        }
        return;
    };
    told(&path, sh::rm_f(&path));
    if state["update"].is_string() {
        record(a.root, &Value::Null);
    }
    match create(a, "post", &description(names), &["--pre-number", number]) {
        Ok(new) => say(&format!("Restore point {new} was made after this change.")),
        Err(why) => say(&format!("Couldn't make a restore point after this change: {why}\nThe one from before it is there.")),
    }
}

/// The transaction at ROOT is over, and had BEGUN to change packages or not. Of one that had not there is nothing to tell, and what was to
/// be told of the change before it still is. (Ctrl+C is near when it says that there is no snapshot.)
pub fn over(root: &str, begun: bool) {
    ended(root, begun);
    let path = at(root, STATE);
    let state = state(&path);
    if state["pacman"].is_null() {
        return;
    }
    let why = &state[if begun { "failed" } else { "earlier" }];
    if why.is_string() {
        keep(&path, &json!({ "failed": why }));
    } else {
        told(&path, sh::rm_f(&path));
    }
}

/// snap-pac's hooks at ROOT are switched off in the last of the FOLDERS, as pacman's manual has it, unless a person has a hook of their
/// own in the place of one: what is to be said about it. This is done once. Who takes the links away afterwards, or installs snap-pac
/// later, wants it.
fn take_over(root: &str, folders: &[String]) -> io::Result<Option<String>> {
    let path = at(root, SWITCHED_OFF);
    let text = sh::cat(&path).unwrap_or_default();
    let mut ours: Vec<String> = text.lines().map(String::from).collect();
    if ours.iter().any(|l| l == DONE) {
        return Ok(None);
    }
    let there = sh::exists(&at(root, THEIR_PROGRAM));
    if there && THEIRS.iter().any(|name| own(root, folders, name).is_some_and(|p| !is_off(&p))) {
        return Ok(None);
    }
    let folder = folders.last().map_or("", String::as_str);
    // (the first one last: it says whose turn it is)
    let on: Vec<String> = THEIRS.iter().rev().filter(|name| runs(root, folders, name)).map(|name| format!("{folder}/{name}")).collect();
    let nobody = there && on.is_empty() && ours.is_empty();
    ours.extend(on.iter().filter(|p| !text.lines().any(|l| l == *p)).cloned());
    let mut list: String = ours.iter().map(|p| format!("{p}\n")).collect();
    sh::mkdir_p(&at(root, "/var/lib/labyrinth"))?;
    if !on.is_empty() {
        // Written down before they are there, so that `leave` finds each of them, and done only once they are on the disk: after a power
        // cut in between the next update goes on with it.
        write_synced(&path, list.as_bytes(), 0o644)?;
        sh::mkdir_p(&at(root, folder))?;
        on.iter().try_for_each(|p| std::os::unix::fs::symlink("/dev/null", at(root, p)))?;
        sync_dir(&at(root, folder))?;
        // what its second hook would have taken away
        sh::rm_f(&at(root, THEIR_NUMBER))?;
    }
    list += DONE;
    write_synced(&path, format!("{list}\n").as_bytes(), 0o644)?;
    let now = "Labyrinth now makes restore points itself, before and after each change to your packages";
    Ok(match () {
        () if nobody => Some(format!(
            "{now}. You turned snap-pac's off. To turn these off too, add links to /dev/null with the names 05-labyrinth-snapshot.hook \
             and zz-snapshot-labyrinth.hook in {folder}."
        )),
        () if !ours.is_empty() && has_settings(root) => Some(format!("{now}, and doesn't read your settings in {THEIR_SETTINGS}.")),
        () => None,
    })
}

/// Whether a person has written settings into snap-pac's file at ROOT: the package's has only remarks.
fn has_settings(root: &str) -> bool {
    let text = fs::read(at(root, THEIR_SETTINGS)).unwrap_or_default();
    String::from_utf8_lossy(&text).lines().map(str::trim).any(|l| !l.is_empty() && !l.starts_with(['#', ';', '[']))
}

/// The hooks that `take_over` switched off at ROOT are on again, for this program goes, and nobody keeps `RECORD` true any more. A person's
/// own link stays.
fn leave(root: &str) -> io::Result<()> {
    let path = at(root, SWITCHED_OFF);
    let ours = sh::cat(&path).unwrap_or_default();
    ours.lines().filter(|l| *l != DONE).map(|l| at(root, l)).filter(|p| is_off(p)).try_for_each(fs::remove_file)?;
    sh::rm_f(&at(root, RECORD))?;
    sh::rm_f(&path)
}

/// A snapshot of the system as it is, after an update without one. Not of half a change, whose own state is there.
fn now(a: &Around) -> i32 {
    let (path, lock) = (state_file(a), at(a.root, PACMAN_LOCK));
    let_go_of(&lock);
    if sh::exists(&lock) {
        eprintln!("{PROG}: {}", update_end::BUSY);
        return 1;
    }
    let was = state(&path);
    match create(a, "single", "after an update without a restore point", &[]) {
        Ok(number) => {
            say(&format!("Restore point {number} has the system as it is now."));
            // (a pacman can have begun meanwhile)
            if state(&path) == was {
                told(&path, sh::rm_f(&path));
            }
            0
        }
        Err(why) => {
            eprintln!("Couldn't make a restore point: {why}");
            1
        }
    }
}

/// When process number PID began, as the kernel counts it.
fn began(pid: i32) -> String {
    // (the program's name comes second, in brackets, and can have anything in it)
    let stat = fs::read(format!("/proc/{pid}/stat")).unwrap_or_default();
    let stat = String::from_utf8_lossy(&stat);
    stat.rsplit_once(')').and_then(|(_, rest)| rest.split_whitespace().nth(19)).unwrap_or_default().into()
}

/// The hook's pacman: the process that runs this one.
fn around<'a>(root: &'a str, folders: &'a [String]) -> Around<'a> {
    let pid = std::os::unix::process::parent_id() as i32;
    let line = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
    let there = |p: &(i32, String)| began(p.0) == p.1;
    Around { root, folders, snapper: "snapper", chroot: !kernel_modules::running_system(), pacman: (pid, began(pid)), there, line }
}

pub fn main(args: &[String]) -> i32 {
    let what = match args {
        [what] => what.as_str(),
        _ => "",
    };
    if matches!(what, "pre" | "post" | "now" | "take-over" | "leave") && sh::euid() != 0 {
        eprintln!("{PROG}: {}", sh::needs_root());
        return 1;
    }
    let folders = folders();
    let a = around("", &folders);
    match what {
        "pre" => pre(&a, skips(std::env::var("SNAP_PAC_SKIP").ok().as_deref())),
        "post" => {
            let mut names = vec![];
            let _ = io::Read::read_to_end(&mut io::stdin(), &mut names);
            post(&a, &names);
        }
        "now" => {
            // (then the note about it goes, or says what else there is)
            return if now(&a) == 0 { sh::status(&["labyrinth-package-hold", "end"]) } else { 1 };
        }
        "take-over" => match take_over("", &folders) {
            Ok(said) => said.iter().for_each(|line| say(line)),
            Err(e) => say(&format!("{PROG}: snap-pac's hooks: {e}")),
        },
        "leave" => told("snap-pac's hooks", leave("")),
        "-h" | "--help" => print!("{DOC}"),
        _ => {
            eprint!("{DOC}");
            return 2;
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{script, TempDir};
    use crate::update_end::{look_with, may_restart, tests::with_unified_images, End};

    const UPDATE: &[u8] = b"pacman\0-Syu\0--noconfirm\0";
    const LISTED: &str = "SNAPPER_CONFIGS=\"home root\"\n";

    /// A system with snapper, which writes down what it is asked and answers with BODY.
    fn system(body: &str) -> TempDir {
        let t = TempDir::new();
        into(&t, body);
        t
    }

    /// The same in the system T.
    fn into(t: &TempDir, body: &str) {
        write(t, CONFIGS, LISTED);
        script(&t.p("snapper"), &format!("printf '<%s>' \"$@\" >> '{0}/asked'; echo >> '{0}/asked'\n{body}", t.p("")));
        fs::create_dir_all(t.p("run")).unwrap();
    }

    fn write(t: &TempDir, path: &str, text: &str) {
        let path = at(&t.p(""), path);
        fs::create_dir_all(path.rsplit_once('/').unwrap().0).unwrap();
        fs::write(path, text).unwrap();
    }

    fn asked(t: &TempDir) -> String {
        let said = fs::read_to_string(t.p("asked")).unwrap_or_default();
        let _ = fs::remove_file(t.p("asked"));
        said
    }

    fn hooks() -> Vec<String> {
        vec!["/etc/pacman.d/hooks".into()]
    }

    /// What `f` does with the hook of pacman number PID, which has this command LINE.
    fn by(t: &TempDir, pid: i32, line: &[u8], f: &dyn Fn(&Around)) {
        let (root, snapper) = (t.p(""), t.p("snapper"));
        let root = root.trim_end_matches('/');
        let pacman = (pid, "100".into());
        f(&Around { root, folders: &hooks(), snapper: &snapper, chroot: false, pacman, there: |_| true, line: line.to_vec() });
    }

    fn before(t: &TempDir, pid: i32, line: &[u8]) {
        by(t, pid, line, &|a| pre(a, false));
    }

    fn after(t: &TempDir, pid: i32) {
        by(t, pid, UPDATE, &|a| post(a, b"mesa\nsystemd\n"));
    }

    #[test]
    fn a_pair_around_each_change() {
        let t = system("echo 41");
        before(&t, 7, UPDATE);
        let options = "<--config><root><create><--print-number><--cleanup-algorithm><number><--type>";
        assert_eq!(asked(&t), format!("{options}<pre><--description><pacman -Syu --noconfirm>\n"));
        after(&t, 7);
        assert_eq!(asked(&t), format!("{options}<post><--pre-number><41><--description><mesa systemd>\n"));
        after(&t, 7);
        assert_eq!(asked(&t), "", "one second snapshot for each first one");
    }

    fn in_chroot<'a>(a: &Around<'a>) -> Around<'a> {
        Around { chroot: true, line: a.line.clone(), pacman: a.pacman.clone(), ..*a }
    }

    /// A chroot has the running system's /run, and no service to ask.
    #[test]
    fn a_change_in_a_chroot_is_not_the_running_systems() {
        let t = system("echo 41");
        by(&t, 7, UPDATE, &|a| pre(&in_chroot(a), false));
        assert!(asked(&t).starts_with("<--no-dbus><--config>"));
        by(&t, 7, UPDATE, &|a| post(&in_chroot(a), b"mesa\n"));
        assert!(asked(&t).contains("<--pre-number><41>"));
        into(&t, "exit 1");
        by(&t, 7, UPDATE, &|a| pre(&in_chroot(a), false));
        assert!(failed(&t.p("")).is_none(), "the running system had no update");
        before(&t, 8, UPDATE);
        into(&t, "echo 42");
        by(&t, 9, UPDATE, &|a| pre(&in_chroot(a), false));
        by(&t, 9, UPDATE, &|a| post(&in_chroot(a), b"mesa\n"));
        assert!(failed(&t.p("")).is_some(), "what is told of the running system's own stays");
    }

    /// The faults of snap-pac's: a `%` stopped pacman, and a shell read the line.
    #[test]
    fn whatever_the_command_line_has_is_one_argument() {
        let t = system("echo 41");
        let said = |line: &[u8]| {
            before(&t, 7, line);
            let asked = asked(&t);
            assert!(t.p("made").len() > 1 && !sh::exists(&t.p("made")), "{asked}");
            asked.split_once("<--description>").unwrap().1.trim_end().to_string()
        };
        assert_eq!(said(b"pacman\0-U\0https://x/a-1%3A2-1.pkg.tar.zst\0"), "<pacman -U https://x/a-1%3A2-1.pkg.tar.zst>");
        assert_eq!(said(b"pacman\0-U\0a\"b'c`d\\e\0"), "<pacman -U a\"b'c`d\\e>");
        let harm = format!("pacman\0-U\0$(touch {0});touch {0}\0", t.p("made"));
        let line: String = harm.trim_end_matches('\0').replace('\0', " ").chars().take(72).collect();
        assert_eq!(said(harm.as_bytes()), format!("<{line}>"));
        assert_eq!(said(b"pacman\0-U\0a\nb\tc\x1b[1m\0"), "<pacman -U a b c [1m>");
        assert_eq!(said(b"pacman\0-U\0\xff\xfe.zst\0"), "<pacman -U \u{fffd}\u{fffd}.zst>");
        assert_eq!(said(b""), "<>");
        let long = said(format!("pacman\0-S\0{}\0", "ü".repeat(100)).as_bytes());
        assert_eq!(long.chars().count(), 72 + 2, "cut between two letters: {long}");
    }

    #[test]
    fn none_where_snapper_has_no_configuration_or_none_is_wanted() {
        let t = system("echo 41");
        fs::remove_file(at(&t.p(""), CONFIGS)).unwrap();
        before(&t, 7, UPDATE);
        write(&t, CONFIGS, "SNAPPER_CONFIGS=\"home roots\"\n");
        before(&t, 7, UPDATE);
        write(&t, CONFIGS, LISTED);
        by(&t, 7, UPDATE, &|a| pre(a, true));
        after(&t, 7);
        assert_eq!(asked(&t), "");
        assert!(failed(&t.p("")).is_none() && without(&t.p("")).is_none());
        // half a configuration: snapper is asked, and what it says is told
        write(&t, CONFIGS, "SNAPPER_CONFIGS=\"\"\n");
        write(&t, "/etc/snapper/configs/root", "");
        before(&t, 7, UPDATE);
        assert_ne!(asked(&t), "");
        for (value, skip) in [("y", true), ("Yes", true), ("TRUE", true), ("1", true), ("n", false), ("0", false), ("", false)] {
            assert_eq!(skips(Some(value)), skip, "{value}");
        }
        assert!(!skips(None));
    }

    #[test]
    fn the_second_snapshot_belongs_to_the_same_pacman_only() {
        let t = system("echo 41");
        before(&t, 7, UPDATE);
        asked(&t);
        after(&t, 8);
        assert_eq!(asked(&t), "", "the pacman of the first one was killed");
        // the update that brings this program: snap-pac took the first one, nothing of ours is there and nothing is to be said
        after(&t, 9);
        assert_eq!(asked(&t), "");
        assert!(failed(&t.p("")).is_none() && without(&t.p("")).is_none());
        // an install that belongs to the update leaves no number for a later one
        before(&t, 7, UPDATE);
        by(&t, 7, UPDATE, &|a| pre(a, true));
        asked(&t);
        after(&t, 7);
        assert_eq!(asked(&t), "");
    }

    /// The note for the desktop, as the last hook leaves it.
    fn note(t: &TempDir) -> Option<Value> {
        let path = t.p("note.json");
        look_with(t.p("").trim_end_matches('/'), End::Whole, &[], Some(&path), &|_| true);
        assert!(may_restart(&path), "no reason against a restart");
        fs::read(path).ok().map(|text| serde_json::from_slice(&text).unwrap())
    }

    #[test]
    fn an_update_without_a_snapshot_goes_on_and_is_told() {
        let t = with_unified_images();
        into(&t, "echo 'a warning' >&2; echo 'IO Error (No space left on device).' >&2; exit 1");
        assert_eq!(note(&t), None);
        before(&t, 7, UPDATE);
        assert_eq!(failed(&t.p("")).as_deref(), Some("IO Error (No space left on device)."), "snapper's last word");
        assert_eq!(without(&t.p("")).unwrap().len(), "2026-12-30 04:05:06".len());
        asked(&t);
        after(&t, 7);
        assert_eq!(asked(&t), "", "no second one without the first");
        // what belongs to that update takes nothing off it
        by(&t, 8, b"pacman\0-S\0new\0", &|a| pre(a, true));
        assert!(failed(&t.p("")).is_some());
        let told = note(&t).expect("a note");
        assert_eq!((told["title"].as_str(), told["command"].as_str()), (Some("This update has no restore point"), Some(COMMAND)));
        assert!(
            told["text"].as_str().unwrap().ends_with("last changed: IO Error (No space left on device). You can't go back to before that."),
            "{told}"
        );
        // an app that is installed with a snapshot ends the note; the update still has none
        script(&t.p("snapper"), "echo 42");
        before(&t, 9, b"pacman\0-S\0krita\0");
        assert!(failed(&t.p("")).is_none() && without(&t.p("")).is_some());
        assert_eq!(note(&t), None);
        before(&t, 10, UPDATE);
        after(&t, 10);
        assert!(without(&t.p("")).is_none(), "the next update has one");
    }

    #[test]
    fn why_there_is_none_is_said_whatever_snapper_does() {
        for (body, why) in [
            (
                "echo \"The config 'root' does not exist.\nSee 'man snapper' for further instructions.\" >&2; exit 1",
                "The config 'root' does not exist.",
            ),
            ("exit 3", "snapper failed (exit code 3)"),
            ("echo nothing", "snapper failed (exit code 0)"),
            ("kill -9 $$", "snapper failed (exit code -1)"),
        ] {
            let t = system(body);
            before(&t, 7, b"pacman\0-S\0krita\0");
            assert_eq!(failed(&t.p("")).as_deref(), Some(why));
            assert!(without(&t.p("")).is_none(), "an app is no update of the system");
        }
        let t = system("");
        fs::remove_file(t.p("snapper")).unwrap();
        before(&t, 7, UPDATE);
        assert!(failed(&t.p("")).unwrap().contains("No such file"), "snapper is gone");
    }

    #[test]
    fn a_snapshot_afterwards_ends_the_note() {
        let t = system("exit 1");
        before(&t, 7, UPDATE);
        by(&t, 8, b"", &|a| assert_eq!(now(a), 1));
        assert!(failed(&t.p("")).is_some());
        script(&t.p("snapper"), "echo 43");
        by(&t, 8, b"", &|a| assert_eq!(now(a), 0));
        assert!(failed(&t.p("")).is_none() && without(&t.p("")).is_some());
        into(&t, "echo 43");
        // not while a pacman works, whose own state that is (this process has the lock open, as pacman does)
        before(&t, 9, UPDATE);
        asked(&t);
        write(&t, PACMAN_LOCK, "");
        let held = fs::File::open(at(&t.p(""), PACMAN_LOCK)).unwrap();
        by(&t, 8, b"", &|a| assert_eq!(now(a), 1));
        assert_eq!(asked(&t), "");
        drop(held);
        after(&t, 9);
        assert!(asked(&t).contains("<--pre-number><43>"));
        // nor when one began while the snapshot was taken
        script(&t.p("snapper"), &format!("echo '{{\"failed\":\"its own\"}}' > '{}'; echo 44", at(&t.p(""), STATE)));
        by(&t, 8, b"", &|a| assert_eq!(now(a), 0));
        assert_eq!(failed(&t.p("")).as_deref(), Some("its own"));
    }

    /// A system with snap-pac.
    fn with_snap_pac() -> TempDir {
        let t = system("echo 41");
        for hook in THEIRS {
            write(&t, &format!("{HOOKS}/{hook}"), "");
        }
        write(&t, THEIR_PROGRAM, "");
        t
    }

    /// Where a person's own hook NAME lies in the system T.
    fn place(t: &TempDir, name: &str) -> String {
        t.p(&format!("etc/pacman.d/hooks/{name}"))
    }

    fn off(t: &TempDir) -> [bool; 2] {
        THEIRS.map(|name| is_off(&place(t, name)))
    }

    fn link(t: &TempDir, name: &str) {
        fs::create_dir_all(t.p("etc/pacman.d/hooks")).unwrap();
        std::os::unix::fs::symlink("/dev/null", place(t, name)).unwrap();
    }

    fn take(t: &TempDir) -> Option<String> {
        take_over(&t.p(""), &hooks()).unwrap()
    }

    #[test]
    fn snap_pac_is_switched_off_once_and_on_again_when_this_goes() {
        let t = with_snap_pac();
        before(&t, 7, UPDATE);
        assert_eq!(asked(&t), "", "never two of them");
        write(&t, THEIR_NUMBER, "2");
        assert_eq!(take(&t), None);
        assert_eq!(off(&t), [true, true]);
        assert!(!sh::exists(&at(&t.p(""), THEIR_NUMBER)), "its second hook pairs nothing with it once it is on again");
        before(&t, 7, UPDATE);
        assert_ne!(asked(&t), "");
        with_earlier(&t);
        leave(&t.p("")).unwrap();
        assert_eq!(off(&t), [false, false]);
        assert!(!sh::exists(&at(&t.p(""), SWITCHED_OFF)) && without(&t.p("")).is_none());
        // snap-pac's snapshot counts, once its update has begun
        for (line, begun, left) in [(UPDATE, false, true), (b"pacman\0-S\0krita\0", true, true), (UPDATE, true, false)] {
            with_earlier(&t);
            before(&t, 7, line);
            over(&t.p(""), begun);
            assert_eq!((asked(&t).as_str(), without(&t.p("")).is_some()), ("", left));
        }
        // somebody who takes the links away has snap-pac back, also after the next update
        write(&t, THEIR_SETTINGS, "[root]\ndesc_limit = 50\n");
        assert!(take(&t).unwrap().ends_with("doesn't read your settings in /etc/snap-pac.ini."));
        THEIRS.iter().for_each(|name| fs::remove_file(place(&t, name)).unwrap());
        assert_eq!((take(&t), off(&t)), (None, [false, false]));
        // and so has somebody who installs it later
        let t = system("echo 41");
        assert_eq!(take(&t), None);
        assert!(!sh::exists(&t.p("etc/pacman.d")));
        THEIRS.iter().for_each(|hook| write(&t, &format!("{HOOKS}/{hook}"), ""));
        write(&t, THEIR_PROGRAM, "");
        assert_eq!((take(&t), off(&t)), (None, [false, false]));
        leave(&t.p("")).unwrap();
    }

    /// Where a power cut in the middle of it leaves it.
    #[test]
    fn a_switch_that_was_cut_short_is_finished_by_the_next_update() {
        let folder = &hooks()[0];
        for links in [&[][..], &THEIRS[1..], &THEIRS[..1], &THEIRS[..]] {
            let t = with_snap_pac();
            write(&t, SWITCHED_OFF, &format!("{folder}/{}\n{folder}/{}\n", THEIRS[1], THEIRS[0]));
            links.iter().for_each(|name| link(&t, name));
            write(&t, THEIR_SETTINGS, "[root]\nsnapshot = False\n");
            assert!(take(&t).unwrap().ends_with("doesn't read your settings in /etc/snap-pac.ini."), "{links:?}");
            assert_eq!((take(&t), off(&t)), (None, [true, true]), "said once");
            let said = fs::read_to_string(at(&t.p(""), SWITCHED_OFF)).unwrap();
            assert_eq!(said.lines().count(), 3, "{said}");
            assert!(said.ends_with("\ndone\n"));
            leave(&t.p("")).unwrap();
            assert_eq!(off(&t), [false, false]);
        }
        // `leave` finds what an error in the middle has left: each link is written down first, the one that says whose turn it is last
        let t = with_snap_pac();
        write(&t, "/etc/pacman.d/hooks", "no folder");
        assert!(take_over(&t.p(""), &hooks()).is_err());
        assert_eq!(fs::read_to_string(at(&t.p(""), SWITCHED_OFF)).unwrap(), format!("{folder}/{}\n{folder}/{}\n", THEIRS[1], THEIRS[0]));
    }

    #[test]
    fn a_persons_own_hooks_stay() {
        for own in THEIRS {
            let t = with_snap_pac();
            write(&t, &format!("/etc/pacman.d/hooks/{own}"), "mine");
            assert_eq!(take(&t), None);
            assert_eq!(fs::read_to_string(place(&t, own)).unwrap(), "mine");
            before(&t, 7, UPDATE);
            assert_eq!(asked(&t), "", "snap-pac goes on");
        }
        // one switched off by the person: the other goes too, and their link is not ours to take away
        for (own, left) in [(THEIRS[0], [true, false]), (THEIRS[1], [false, true])] {
            let t = with_snap_pac();
            link(&t, own);
            assert_eq!((take(&t), off(&t)), (None, [true, true]));
            leave(&t.p("")).unwrap();
            assert_eq!(off(&t), left);
        }
        // both: there will be snapshots again, and it is said how to have none
        let t = with_snap_pac();
        THEIRS.iter().for_each(|name| link(&t, name));
        let said = take(&t).unwrap();
        assert!(said.contains("05-labyrinth-snapshot.hook and zz-snapshot-labyrinth.hook in /etc/pacman.d/hooks"), "{said}");
        assert_eq!(take(&t), None, "once");
        leave(&t.p("")).unwrap();
        assert_eq!(off(&t), [true, true]);
    }

    /// `HookDir` in pacman.conf: pacman does not look at its usual folder then, and the last one counts.
    #[test]
    fn the_links_are_where_pacman_reads_its_hooks() {
        let t = with_snap_pac();
        let (root, folders) = (t.p(""), ["/etc/a".to_string(), "/etc/b".to_string()]);
        take_over(&root, &folders).unwrap();
        assert!(THEIRS.iter().all(|name| is_off(&t.p(&format!("etc/b/{name}"))) && !runs(&root, &folders, name)));
        assert!(THEIRS.iter().all(|name| runs(&root, &hooks(), name)));
        leave(&root).unwrap();
        assert!(THEIRS.iter().all(|name| runs(&root, &folders, name)));
        write(&t, &format!("/etc/a/{}", THEIRS[0]), "mine");
        assert_eq!(take_over(&root, &folders).unwrap(), None);
        assert!(runs(&root, &folders, THEIRS[1]), "theirs in the first folder counts too");
        write(&t, &format!("/etc/b/{}", THEIRS[0]), "theirs");
        assert_eq!(own(&root, &folders, THEIRS[0]), Some(at(&root, &format!("/etc/b/{}", THEIRS[0]))), "the last one counts");
        for (said, folders) in [
            ("", &["/etc/pacman.d/hooks"][..]),
            ("/etc/a/\n/etc/b/\n", &["/etc/a", "/etc/b"]),
            ("/usr/share/libalpm/hooks/\n/etc/pacman.d/hooks/\n", &["/etc/pacman.d/hooks"]),
            ("/etc/pacman.d/hooks/\n/usr/share/libalpm/hooks/\n", &["/etc/pacman.d/hooks", HOOKS]),
            ("/usr/share/libalpm/hooks/\n", &[HOOKS]),
        ] {
            assert_eq!(folders_in(said), folders, "{said}");
        }
    }

    const EARLIER: &str = "2026-12-01 01:02:03";

    /// An earlier update without a snapshot.
    fn with_earlier(t: &TempDir) {
        write(t, RECORD, &format!("{{\"date\":\"{EARLIER}\"}}\n"));
    }

    #[test]
    fn an_update_that_changed_nothing_is_none() {
        let t = system("exit 1");
        let root = t.p("");
        // stopped (Ctrl+C) before the first change
        before(&t, 7, UPDATE);
        assert!(failed(&root).is_some() && without(&root).is_some());
        over(&root, false);
        assert!(failed(&root).is_none() && without(&root).is_none());
        // the update before it had none either, and that is still so
        with_earlier(&t);
        before(&t, 7, UPDATE);
        assert_ne!(without(&root).unwrap(), EARLIER);
        over(&root, false);
        assert_eq!(without(&root).as_deref(), Some(EARLIER));
        // also when this one had its snapshot
        into(&t, "echo 41");
        before(&t, 7, UPDATE);
        assert_eq!(without(&root), None, "it is under way");
        over(&root, false);
        assert_eq!(without(&root).as_deref(), Some(EARLIER));
        assert!(!sh::exists(&at(&root, STATE)));
        // one that changed packages has its snapshot, whole or cut short
        for whole in [true, false] {
            with_earlier(&t);
            into(&t, "echo 41");
            before(&t, 7, UPDATE);
            if whole {
                after(&t, 7);
            } else {
                over(&root, true);
            }
            assert!(without(&root).is_none() && !sh::exists(&at(&root, STATE)));
        }
    }

    /// The note about the last change stays true when the next one is stopped before it has changed anything.
    #[test]
    fn what_is_told_of_the_change_before_stays() {
        let t = system("echo first >&2; exit 1");
        let root = t.p("");
        before(&t, 7, UPDATE);
        over(&root, true);
        let date = without(&root);
        for (body, line) in
            [("exit 1", UPDATE), ("echo 41", UPDATE), ("exit 1", b"pacman\0-S\0krita\0"), ("echo 41", b"pacman\0-S\0krita\0")]
        {
            into(&t, body);
            before(&t, 8, line);
            over(&root, false);
            assert_eq!((failed(&root).as_deref(), without(&root)), (Some("first"), date.clone()), "{body}");
        }
        // Ctrl+C while snapper works, which ends this program too
        over(&root, false);
        by(&t, 9, UPDATE, &|a| pre(a, true));
        over(&root, false);
        assert_eq!(failed(&root).as_deref(), Some("first"));
    }

    /// pacman alone was ended while snapper worked: the change was over before anything could be written down about it.
    #[test]
    fn a_pacman_that_is_gone_leaves_nothing() {
        for body in ["exit 1", "echo 41"] {
            let t = system(body);
            with_earlier(&t);
            by(&t, 7, UPDATE, &|a| pre(&Around { there: |_| false, line: a.line.clone(), pacman: a.pacman.clone(), ..*a }, false));
            assert!(asked(&t).contains("<pre>") && !sh::exists(&t.p("run/labyrinth-snapshot.json")));
            assert_eq!(fs::read_to_string(t.p(&RECORD[1..])).unwrap(), format!("{{\"date\":\"{EARLIER}\"}}\n"));
        }
        let folders = hooks();
        let mut a = around("", &folders);
        assert!((a.there)(&a.pacman));
        a.pacman.1 += "0";
        assert!(!(a.there)(&a.pacman), "another process has its number now");
    }

    /// An install with more options than the description has room for says in the whole line that it is none.
    #[test]
    fn an_app_with_a_long_line_is_no_update() {
        let options = b"pacman\0-S\0--noconfirm\0--needed\0--asexplicit\0--cachedir\0/var/cache/pacman/pkg\0--overwrite\0/opt/*\0".to_vec();
        for (last, update) in [(&b"app\0"[..], false), (b"--needed\0app\0", false), (b"-u\0", true)] {
            let t = system("exit 1");
            before(&t, 7, &[&options, last].concat());
            assert_eq!((failed(&t.p("")).is_some(), without(&t.p("")).is_some()), (true, update));
        }
    }

    /// A full disk has no room for either, and the change of the packages can make some.
    #[test]
    fn the_record_is_written_again_at_the_end() {
        let t = system("exit 1");
        before(&t, 7, UPDATE);
        let date = without(&t.p(""));
        fs::remove_file(at(&t.p(""), RECORD)).unwrap();
        after(&t, 7);
        assert_eq!(without(&t.p("")), date);
        assert!(failed(&t.p("")).is_some());
        fs::remove_file(at(&t.p(""), RECORD)).unwrap();
        before(&t, 8, b"pacman\0-S\0krita\0");
        after(&t, 8);
        assert!(without(&t.p("")).is_none(), "an app is no update");
    }

    /// snapper ends with 1 when a plugin of somebody's does, and has made the snapshot.
    #[test]
    fn a_snapshot_that_is_there_counts() {
        let t = system("echo 41; echo \"Client-side plugin 'x' failed.\" >&2; exit 1");
        before(&t, 7, UPDATE);
        assert!(failed(&t.p("")).is_none() && without(&t.p("")).is_none());
        asked(&t);
        after(&t, 7);
        assert!(asked(&t).contains("<--pre-number><41>"));
        by(&t, 8, b"", &|a| assert_eq!(now(a), 0));
    }

    #[test]
    fn a_persons_settings_for_snap_pac_are_seen() {
        let t = TempDir::new();
        assert!(!has_settings(&t.p("")));
        for (text, own) in [("# a remark\n\n#[root]\n#snapshot = True\n[root]\n", false), ("[root]\n desc_limit = 50\n", true)] {
            write(&t, THEIR_SETTINGS, text);
            assert_eq!(has_settings(&t.p("")), own, "{text}");
        }
    }

    /// The hook's own pacman, found as the process that runs this one.
    #[test]
    fn the_pacman_is_the_process_above() {
        let folders = folders();
        let (a, b) = (around("", &folders), around("", &folders));
        assert_eq!((a.pacman.0, &a.pacman), (std::os::unix::process::parent_id() as i32, &b.pacman));
        assert!(sh::digits(&a.pacman.1) && !a.line.is_empty());
    }
}
