//! What the ports of the shell scripts share: programs started by argv (never a command line, so no quoting or word splitting),
//! the coreutils steps the scripts used done in-process (`install -d`, `sed -i` on whole lines, `>`, `>>`, `rm -f`, `$(cat)`,
//! `head -n1`), bash's order for the names a glob gives (strcoll, as bash, ls and sort use it), `mktemp`, and `date`'s time
//! stamps. Programs that do real system work (mount, btrfs, systemctl, pacman, cp -a ...) are still those programs.

use std::ffi::{CString, OsStr};
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::OnceLock;

static PROG: OnceLock<&'static str> = OnceLock::new();

/// The program's name, for messages ("labyrinth-rollback: ...").
pub fn set_prog(name: &'static str) {
    let _ = PROG.set(name);
}

pub fn prog() -> &'static str {
    PROG.get().copied().unwrap_or("labyrinth")
}

/// Where a program's output or errors go: as ours, or nowhere (>/dev/null).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Io {
    Inherit,
    Null,
}

fn stdio(i: Io) -> Stdio {
    match i {
        Io::Inherit => Stdio::inherit(),
        Io::Null => Stdio::null(),
    }
}

/// What bash says and returns when a program cannot be started: 127 when it is not there, 126 when it cannot be run.
fn not_started(name: &OsStr, e: &io::Error, err: Io) -> i32 {
    let code = if e.kind() == io::ErrorKind::NotFound { 127 } else { 126 };
    if err == Io::Inherit {
        let why = if code == 127 { "command not found".to_string() } else { e.to_string() };
        // never eprintln!, which ends the program when standard error is a terminal that is gone (EIO): a rollback that must
        // finish or put the previous system back calls this
        let _ = writeln!(io::stderr(), "{}: {}: {why}", prog(), name.to_string_lossy());
    }
    code
}

fn code_of(st: std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    st.code().unwrap_or_else(|| 128 + st.signal().unwrap_or(0))
}

fn command<S: AsRef<OsStr>>(argv: &[S]) -> Command {
    let mut c = Command::new(&argv[0]);
    c.args(&argv[1..]);
    c
}

/// Runs C, whose errors go to ERR: its exit code, as $? would be.
fn exit_code(c: &mut Command, err: Io) -> i32 {
    let _ = io::stdout().flush();
    match c.stderr(stdio(err)).status() {
        Ok(st) => code_of(st),
        Err(e) => not_started(c.get_program(), &e, err),
    }
}

/// Run a program with our standard input; its output and errors where asked. The exit code, as $? would be.
pub fn run<S: AsRef<OsStr>>(argv: &[S], out: Io, err: Io) -> i32 {
    exit_code(command(argv).stdout(stdio(out)), err)
}

/// `run` in a process group of its own, so that what the terminal sends its foreground group (Ctrl+C, the SIGHUP of a closed
/// terminal) never reaches it: for a step that must not be cut short once the program has caught those (`catch_signals`),
/// because a program ended after its work was done (a subvolume made or deleted) would report a failure that is not one. The kernel
/// stops one of another group that reads from the terminal, that changes it (the file check of FAT does so first), or that writes to
/// it after `stty tostop`: so it gets no standard input, and the signal for the other two is ignored.
pub fn run_alone<S: AsRef<OsStr>>(argv: &[S], out: Io, err: Io) -> i32 {
    let mut c = command(argv);
    let ignore = || {
        unsafe { libc::signal(libc::SIGTTOU, libc::SIG_IGN) };
        Ok(())
    };
    unsafe { c.pre_exec(ignore) };
    exit_code(c.process_group(0).stdin(Stdio::null()).stdout(stdio(out)), err)
}

/// `run` for one that has the terminal, and may keep it: an interactive shell in a PID namespace of its own (arch-chroot's) cannot give
/// it back, since our process group has no number there. Whoever reads from a terminal that another group has gets an error. From a
/// group that is still there nothing is taken: that is the shell that this program was sent into the background of.
pub fn run_at_terminal<S: AsRef<OsStr>>(argv: &[S]) -> i32 {
    let ours = unsafe { libc::getpgrp() };
    let had = unsafe { libc::tcgetpgrp(0) } == ours;
    let code = status(argv);
    let now = unsafe { libc::tcgetpgrp(0) };
    let gone = || unsafe { libc::kill(-now, 0) } == -1 && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
    if had && now > 1 && now != ours && gone() {
        // (the kernel stops one that is not in front and takes the terminal, unless it ignores that signal)
        unsafe {
            let before = libc::signal(libc::SIGTTOU, libc::SIG_IGN);
            libc::tcsetpgrp(0, ours);
            libc::signal(libc::SIGTTOU, before);
        }
    }
    code
}

/// `run`, and the program ends with us (`ends_with_us`).
pub fn run_with_us<S: AsRef<OsStr>>(argv: &[S], out: Io, err: Io) -> i32 {
    exit_code(ends_with_us(&mut command(argv)).stdout(stdio(out)), err)
}

/// What C starts gets a SIGTERM from the kernel when we end, however that comes about: whoever stops us has nothing else to look
/// for. It counts from the thread that starts it, so that must be one that stays to the end.
pub fn ends_with_us(c: &mut Command) -> &mut Command {
    let us = std::process::id();
    let bind = move || unsafe {
        // (when we ended before the kernel knew of it, nobody sends anything)
        if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) == -1 || libc::getppid() as u32 != us {
            libc::_exit(128 + libc::SIGTERM);
        }
        Ok(())
    };
    unsafe { c.pre_exec(bind) }
}

/// `cmd` (everything as ours): its exit code.
pub fn status<S: AsRef<OsStr>>(argv: &[S]) -> i32 {
    run(argv, Io::Inherit, Io::Inherit)
}

/// `status` with ENV set for it.
pub fn status_with<S: AsRef<OsStr>>(argv: &[S], env: &[(&str, &str)]) -> i32 {
    exit_code(command(argv).envs(env.iter().copied()), Io::Inherit)
}

/// `cmd >/dev/null 2>&1`: did it succeed?
pub fn quiet<S: AsRef<OsStr>>(argv: &[S]) -> bool {
    run(argv, Io::Null, Io::Null) == 0
}

/// The packages of `names` that are installed: one `pacman -Q a b c` for all of them (found ones are printed as "name
/// version", missing ones only as errors), never one call per name. Nothing is asked for no names: `pacman -Q` alone would
/// list every package.
pub fn installed(names: &[&str]) -> std::collections::BTreeSet<String> {
    if names.is_empty() {
        return Default::default();
    }
    let mut argv = vec!["pacman", "-Q"];
    argv.extend_from_slice(names);
    installed_in(names, &capture(&argv, Io::Null).1)
}

/// What `pacman -Q names` printed, as the installed names among them.
pub fn installed_in(names: &[&str], stdout: &[u8]) -> std::collections::BTreeSet<String> {
    String::from_utf8_lossy(stdout)
        .lines()
        .filter_map(|l| l.split_whitespace().next())
        .filter(|n| names.contains(n))
        .map(String::from)
        .collect()
}

/// `$(cmd)` with its errors where asked: the exit code and the output as it came.
pub fn capture<S: AsRef<OsStr>>(argv: &[S], err: Io) -> (i32, Vec<u8>) {
    let _ = io::stdout().flush();
    let child = command(argv).stdout(Stdio::piped()).stderr(stdio(err)).spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return (not_started(argv[0].as_ref(), &e, err), vec![]),
    };
    let mut out = vec![];
    if let Some(mut so) = child.stdout.take() {
        let _ = so.read_to_end(&mut out);
    }
    let code = child.wait().map(code_of).unwrap_or(1);
    (code, out)
}

/// `$(cmd 2>/dev/null)` as text: what bash's command substitution keeps (trailing newlines removed, NUL bytes dropped), with
/// bytes that are not UTF-8 replaced.
pub fn output<S: AsRef<OsStr>>(argv: &[S]) -> String {
    subst(&capture(argv, Io::Null).1)
}

/// What `$(...)` makes of a program's output: trailing newlines removed and NUL bytes dropped (bash drops them, with a warning).
pub fn subst(b: &[u8]) -> String {
    let kept: Vec<u8> = b.iter().copied().filter(|&c| c != 0).collect();
    let mut s = String::from_utf8_lossy(&kept).into_owned();
    while s.ends_with('\n') {
        s.pop();
    }
    s
}

/// `cmd &` in a script: started, not waited for, standard input from /dev/null (bash's rule for background commands without job
/// control), output and errors where asked.
pub fn background<S: AsRef<OsStr>>(argv: &[S], out: Io, err: Io) {
    let _ = io::stdout().flush();
    let _ = command(argv).stdin(Stdio::null()).stdout(stdio(out)).stderr(stdio(err)).spawn();
}

/// `nice -n INC CMD`: the program run with its niceness raised by INC, everything as ours. Its exit code.
pub fn nice<S: AsRef<OsStr>>(inc: i32, argv: &[S]) -> i32 {
    let nicer = move || {
        unsafe { libc::nice(inc) };
        Ok(())
    };
    exit_code(unsafe { command(argv).pre_exec(nicer) }, Io::Inherit)
}

/// `CMD 2>&1`: what it wrote to its output and errors, in the order written, and its exit code.
pub fn combined<S: AsRef<OsStr>>(argv: &[S]) -> (i32, Vec<u8>) {
    let _ = io::stdout().flush();
    let (mut r, w) = match io::pipe() {
        Ok(p) => p,
        Err(_) => return (126, vec![]),
    };
    let mut c = command(argv);
    match w.try_clone() {
        Ok(w2) => c.stdout(w2).stderr(w),
        Err(_) => return (126, vec![]),
    };
    let mut child = match c.spawn() {
        Ok(ch) => ch,
        Err(e) => return (not_started(argv[0].as_ref(), &e, Io::Inherit), vec![]),
    };
    drop(c);
    let mut out = vec![];
    let _ = r.read_to_end(&mut out);
    (child.wait().map(code_of).unwrap_or(1), out)
}

/// `exec cmd`: this process becomes the program (nothing of ours runs after). Returns only when it cannot be started, with
/// bash's exit code for that.
pub fn exec<S: AsRef<OsStr>>(argv: &[S]) -> i32 {
    let _ = io::stdout().flush();
    let e = command(argv).exec();
    not_started(argv[0].as_ref(), &e, Io::Inherit)
}

/// `read -r -p PROMPT ans`: the prompt on standard error when standard input is a terminal (as bash shows it), then one line,
/// without its newline and the blanks around it; "" at the end of input.
pub fn ask(prompt: &str) -> String {
    if stdin_is_terminal() {
        eprint!("{prompt}");
    }
    let mut line = String::new();
    let _ = io::stdin().read_line(&mut line);
    line.trim_matches([' ', '\t', '\n']).to_string()
}

/// `setsid -f CMD > LOG 2>&1`: started in a session of its own with its output into LOG, not waited for (a program that cannot
/// start is said in LOG, as setsid said it). Err: LOG could not be opened (then nothing is started, as bash did).
pub fn detached<S: AsRef<OsStr>>(argv: &[S], env: &[(&str, &str)], log: &str) -> io::Result<()> {
    let f = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o666).open(log)?;
    let mut c = command(argv);
    c.stdout(f.try_clone()?).stderr(f);
    for (k, v) in env {
        c.env(k, v);
    }
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let _ = io::stdout().flush();
    match c.spawn() {
        Ok(_) => Ok(()),
        Err(e) => {
            // where setsid would have said it, the log
            let why = crate::py::strerror(e.raw_os_error().unwrap_or(0));
            let _ = append(log, format!("setsid: failed to execute {}: {why}\n", argv[0].as_ref().to_string_lossy()).as_bytes());
            Ok(())
        }
    }
}

/// `(sleep SECS; CMD >/dev/null 2>&1) &`: a child that waits, then runs the program with no output; not waited for.
pub fn later<S: AsRef<OsStr>>(secs: u64, argv: &[S]) {
    let _ = io::stdout().flush();
    let _ = io::stderr().flush();
    let pid = unsafe { libc::fork() };
    if pid == 0 {
        std::thread::sleep(std::time::Duration::from_secs(secs));
        let code = run(argv, Io::Null, Io::Null);
        unsafe { libc::_exit(code) };
    }
}

/// The ids of the processes running now (the folders of /proc that are numbers), this one left out.
pub fn processes() -> Vec<String> {
    let me = std::process::id().to_string();
    match fs::read_dir("/proc") {
        Ok(rd) => {
            rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|p| digits(p) && *p != me).collect()
        }
        Err(_) => vec![],
    }
}

/// The ids of the processes that the kernel calls NAME (at most 15 letters of it), the lowest first. It is in the kernel's own
/// memory: a command line is in the program's, and whoever reads the one of every process, as pgrep and pkill do whatever they
/// look for, waits for as long as one of these programs hangs.
pub fn named(name: &str) -> Vec<String> {
    let mut pids = processes();
    pids.retain(|pid| fs::read(format!("/proc/{pid}/comm")).is_ok_and(|c| c.strip_suffix(b"\n") == Some(name.as_bytes())));
    pids.sort_by_key(|pid| pid.parse::<u32>().unwrap_or(0));
    pids
}

/// `command -v NAME`: the first file of that name in PATH that may be run (a name with a slash is itself checked).
pub fn which(name: &str) -> Option<String> {
    crate::py::which(name)
}

pub fn have(name: &str) -> bool {
    which(name).is_some()
}

// ---- Ctrl+C and the other ends, for a program that must clean up or undo what it started

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, AtomicOrdering::SeqCst);
}

/// From now on Ctrl+C, a closed terminal (SIGHUP), SIGTERM and SIGQUIT only set a flag (`interrupted`): the program cleans up
/// or undoes what it started, and stops. No SA_RESTART, so a read waiting for an answer ends with EINTR. A program started
/// meanwhile gets the default handling back (exec resets caught signals), so one in the terminal's process group still ends at
/// Ctrl+C, and its failure is seen. The rescue and labyrinth-rollback (which the rescue runs in its own process) share it.
pub fn catch_signals() {
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as usize;
        libc::sigemptyset(&mut sa.sa_mask);
        for s in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP, libc::SIGQUIT] {
            libc::sigaction(s, &sa, std::ptr::null_mut());
        }
    }
}

/// Whether one of `catch_signals`' signals came.
pub fn interrupted() -> bool {
    STOP.load(AtomicOrdering::SeqCst)
}

/// One that came is answered: `interrupted` is false again.
pub fn forget_interrupt() {
    STOP.store(false, AtomicOrdering::SeqCst);
}

/// What a person types at a question, up to Enter and without the blanks around it. None: the input has ended, or one of
/// `catch_signals`' signals came. (Letter by letter: what comes after the line is for the next question.)
pub fn answer() -> Option<String> {
    let mut got = vec![];
    while !interrupted() {
        let mut c = 0u8;
        match unsafe { libc::read(0, (&mut c as *mut u8).cast(), 1) } {
            1 if c != b'\n' => got.push(c),
            0 if got.is_empty() => return None,
            0 | 1 => return Some(String::from_utf8_lossy(&got).trim().to_string()),
            _ if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted => {}
            _ => return None,
        }
    }
    None
}

// ---- tests of files, as [[ ]] does them

/// [[ -e P ]]
pub fn exists(p: &str) -> bool {
    fs::metadata(p).is_ok()
}

/// [[ -f P ]]
pub fn is_file(p: &str) -> bool {
    fs::metadata(p).map(|m| m.is_file()).unwrap_or(false)
}

/// [[ -d P ]]
pub fn is_dir(p: &str) -> bool {
    fs::metadata(p).map(|m| m.is_dir()).unwrap_or(false)
}

/// [[ -s P ]]: there, and not empty.
pub fn non_empty(p: &str) -> bool {
    fs::metadata(p).map(|m| m.len() > 0).unwrap_or(false)
}

/// [[ -b P ]]
pub fn is_block(p: &str) -> bool {
    use std::os::unix::fs::FileTypeExt;
    fs::metadata(p).map(|m| m.file_type().is_block_device()).unwrap_or(false)
}

/// [[ -S P ]]
pub fn is_socket(p: &str) -> bool {
    use std::os::unix::fs::FileTypeExt;
    fs::metadata(p).map(|m| m.file_type().is_socket()).unwrap_or(false)
}

fn access(p: &str, how: i32) -> bool {
    let c = match CString::new(p) {
        Ok(c) => c,
        Err(_) => return false,
    };
    unsafe { libc::faccessat(libc::AT_FDCWD, c.as_ptr(), how, libc::AT_EACCESS) == 0 }
}

/// [[ -x P ]]
pub fn executable(p: &str) -> bool {
    access(p, libc::X_OK)
}

/// [[ -r P ]]
pub fn readable(p: &str) -> bool {
    access(p, libc::R_OK)
}

/// [[ -t 0 ]]
pub fn stdin_is_terminal() -> bool {
    unsafe { libc::isatty(0) == 1 }
}

pub fn euid() -> u32 {
    unsafe { libc::geteuid() }
}

/// What a person types before one of our programs to run it as root. run0 comes with systemd (256 and later) and is on
/// every install, 1.0, 1.1 and new ones; sudo is not (a 1.1 install has none until it takes labyrinth-sudo-rs, LAB-135).
/// run0 tells the program who asked the way sudo does (SUDO_USER, SUDO_UID, SUDO_GID). The engineering agent's programs
/// (labyrinth-agent-*) are the exception: they are built on sudo's rules and say sudo.
pub const AS_ROOT: &str = "run0";

/// "needs root: run it with run0", the one wording of every program a person starts by hand.
pub fn needs_root() -> String {
    format!("needs root: run it with {AS_ROOT}")
}

// ---- reading

/// `$(cat P)` (errors to /dev/null): None when it cannot be read.
pub fn cat(p: &str) -> Option<String> {
    fs::read(p).ok().map(|b| subst(&b))
}

/// `$(head -n1 P)`: the first line; None when it cannot be read.
pub fn head1(p: &str) -> Option<String> {
    let b = fs::read(p).ok()?;
    let first = b.split(|&c| c == b'\n').next().unwrap_or(&[]);
    Some(subst(first))
}

/// The lines of a file as sed, grep and awk see them (split at \n; a last line without one is a line).
pub fn lines(b: &[u8]) -> Vec<&[u8]> {
    if b.is_empty() {
        return vec![];
    }
    let body = b.strip_suffix(b"\n").unwrap_or(b);
    body.split(|&c| c == b'\n').collect()
}

/// `tail -N`: the last N lines as they are (a last line without its newline stays without).
pub fn tail(b: &[u8], n: usize) -> &[u8] {
    let mut i = if b.ends_with(b"\n") { b.len() - 1 } else { b.len() };
    let mut seen = 0;
    while i > 0 {
        i -= 1;
        if b[i] == b'\n' {
            seen += 1;
            if seen == n {
                return &b[i + 1..];
            }
        }
    }
    b
}

/// `grep -q` with a test on each line (no file: no match).
pub fn grep(p: &str, test: impl Fn(&[u8]) -> bool) -> bool {
    fs::read(p).map(|b| lines(&b).into_iter().any(test)).unwrap_or(false)
}

/// The line starts with these bytes.
pub fn starts(line: &[u8], prefix: &str) -> bool {
    line.starts_with(prefix.as_bytes())
}

/// The bytes are somewhere in the line.
pub fn contains(line: &[u8], what: &str) -> bool {
    let w = what.as_bytes();
    !w.is_empty() && line.windows(w.len()).any(|x| x == w)
}

/// [[:space:]] in the C locale (what grep's ^[[:space:]]* skips in these files).
pub fn space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | b'\x0b' | b'\x0c' | b'\r')
}

/// The line with the blanks ([[:space:]]) at its start removed.
pub fn lstrip(line: &[u8]) -> &[u8] {
    let n = line.iter().take_while(|&&c| space(c)).count();
    &line[n..]
}

// ---- writing

/// `> P`: created with mode 0666 less the umask (an existing file keeps its mode), emptied, written; through a link at P as the
/// shell does.
pub fn write(p: &str, data: &[u8]) -> io::Result<()> {
    let mut f = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o666).open(p)?;
    f.write_all(data)
}

/// `>> P`
pub fn append(p: &str, data: &[u8]) -> io::Result<()> {
    let mut f = fs::OpenOptions::new().append(true).create(true).mode(0o666).open(p)?;
    f.write_all(data)
}

/// `echo LINE >> P`, but on a line of its own: when the file does not end with a newline, one is written first (the scripts'
/// `echo >>` glued the new setting to the end of the last line then).
pub fn append_line(p: &str, line: &str) -> io::Result<()> {
    let ends_open = fs::read(p).map(|b| !b.is_empty() && !b.ends_with(b"\n")).unwrap_or(false);
    let mut data = Vec::new();
    if ends_open {
        data.push(b'\n');
    }
    data.extend_from_slice(line.as_bytes());
    data.push(b'\n');
    append(p, &data)
}

/// A new file written whole in P's folder and renamed onto P: whoever reads P sees the old or the new one, never half of it, and
/// a link at P is replaced, not followed. Mode and owner as given (the umask does not apply).
pub fn replace_file(p: &str, data: &[u8], mode: u32, owner: Option<(u32, u32)>) -> io::Result<()> {
    let dir = match Path::new(p).parent() {
        Some(d) if !d.as_os_str().is_empty() => d.to_path_buf(),
        _ => Path::new(".").to_path_buf(),
    };
    let base = Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let (tmp, mut f) = mkstemp(&format!("{}/.{base}.XXXXXX", dir.display()))?;
    let done = (|| {
        f.write_all(data)?;
        if let Some((u, g)) = owner {
            std::os::unix::fs::fchown(&f, Some(u), Some(g))?;
        }
        f.set_permissions(fs::Permissions::from_mode(mode))?;
        f.sync_all()?;
        fs::rename(&tmp, p)
    })();
    if done.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    done
}

/// `sed -i` with a change on whole lines: each line (without its newline) is given to `edit`, which returns the new line or
/// None to keep it. Written as sed -i writes: a new file in the same folder with the old one's mode and owner, renamed onto it
/// (a link there is replaced by the file, as sed does without --follow-symlinks); a last line without a newline stays without.
/// Nothing is written when no line changed. Err: the file could not be read or written.
pub fn sed_i(p: &str, mut edit: impl FnMut(&[u8]) -> Option<Vec<u8>>) -> io::Result<bool> {
    let old = fs::read(p)?;
    let meta = fs::symlink_metadata(p)?;
    let meta = if meta.file_type().is_symlink() { fs::metadata(p)? } else { meta };
    let mut new = Vec::with_capacity(old.len() + 64);
    let mut changed = false;
    for piece in old.split_inclusive(|&c| c == b'\n') {
        let (line, nl) = match piece.strip_suffix(b"\n") {
            Some(l) => (l, true),
            None => (piece, false),
        };
        match edit(line) {
            Some(l) => {
                changed |= l != line;
                new.extend_from_slice(&l);
            }
            None => new.extend_from_slice(line),
        }
        if nl {
            new.push(b'\n');
        }
    }
    if changed {
        replace_file(p, &new, meta.mode() & 0o7777, Some((meta.uid(), meta.gid())))?;
    }
    Ok(changed)
}

/// `rm -f P` (a folder is an error, as for rm).
pub fn rm_f(p: &str) -> io::Result<()> {
    match fs::remove_file(p) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        r => r,
    }
}

/// `rm -rf P`: a folder with all it holds, a file, or a link (never what it points to); nothing there is no error.
pub fn rm_rf(p: &str) -> io::Result<()> {
    match fs::symlink_metadata(p) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(m) if m.is_dir() => fs::remove_dir_all(p),
        Ok(_) => fs::remove_file(p),
    }
}

/// `install -d [-m MODE] [-o USER -g GROUP] P`: the folders on the way that are missing are made with mode 0755 (whatever the
/// umask), then P is given MODE and the owner, also when it was already there (as install does).
pub fn install_dir(p: &str, mode: u32, owner: Option<(u32, u32)>) -> io::Result<()> {
    let path = Path::new(p);
    let mut missing = vec![];
    let mut cur = Some(path);
    while let Some(c) = cur {
        if c.as_os_str().is_empty() || fs::metadata(c).is_ok() {
            break;
        }
        missing.push(c.to_path_buf());
        cur = c.parent();
    }
    for d in missing.iter().rev() {
        match fs::create_dir(d) {
            Ok(()) => fs::set_permissions(d, fs::Permissions::from_mode(0o755))?,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && is_dir(&d.to_string_lossy()) => {}
            Err(e) => return Err(e),
        }
    }
    if !fs::metadata(p)?.is_dir() {
        return Err(io::Error::from_raw_os_error(libc::ENOTDIR));
    }
    if let Some((u, g)) = owner {
        std::os::unix::fs::chown(p, Some(u), Some(g))?;
    }
    fs::set_permissions(p, fs::Permissions::from_mode(mode))
}

/// `mkdir -p P`: the missing folders made with 0777 less the umask.
pub fn mkdir_p(p: &str) -> io::Result<()> {
    fs::create_dir_all(p)
}

/// `mkdir -p -m MODE P`: the missing folders on the way with 0777 less the umask (and u+wx), P itself with MODE when it is made
/// (a folder already there keeps its mode).
pub fn mkdir_p_mode(p: &str, mode: u32) -> io::Result<()> {
    if is_dir(p) {
        return Ok(());
    }
    if let Some(parent) = Path::new(p).parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    match fs::create_dir(p) {
        Ok(()) => fs::set_permissions(p, fs::Permissions::from_mode(mode)),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && is_dir(p) => Ok(()),
        Err(e) => Err(e),
    }
}

/// The ids of an account and a group by name (the system's own lookup, as install -o/-g and chown do).
pub fn user_id(name: &str) -> Option<(u32, u32)> {
    let c = CString::new(name).ok()?;
    let mut buf = vec![0u8; 4096];
    loop {
        // (getpwnam answers every thread in the same place)
        let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
        let mut found: *mut libc::passwd = std::ptr::null_mut();
        let rc = unsafe { libc::getpwnam_r(c.as_ptr(), &mut pw, buf.as_mut_ptr().cast(), buf.len(), &mut found) };
        if rc == libc::ERANGE && buf.len() < 1 << 20 {
            buf.resize(buf.len() * 2, 0);
            continue;
        }
        return (rc == 0 && !found.is_null()).then_some((pw.pw_uid, pw.pw_gid));
    }
}

pub fn group_id(name: &str) -> Option<u32> {
    let c = CString::new(name).ok()?;
    let gr = unsafe { libc::getgrnam(c.as_ptr()) };
    if gr.is_null() {
        None
    } else {
        Some(unsafe { (*gr).gr_gid })
    }
}

// ---- temporary files

/// `mktemp -d TEMPLATE` (ending in XXXXXX): a new folder only we may enter (0700).
pub fn mkdtemp(template: &str) -> io::Result<String> {
    let mut b = CString::new(template)?.into_bytes_with_nul();
    let r = unsafe { libc::mkdtemp(b.as_mut_ptr() as *mut libc::c_char) };
    if r.is_null() {
        return Err(io::Error::last_os_error());
    }
    b.pop();
    Ok(String::from_utf8_lossy(&b).into_owned())
}

/// `mktemp TEMPLATE`: a new empty file only we may read (0600), open for writing.
pub fn mkstemp(template: &str) -> io::Result<(String, fs::File)> {
    use std::os::fd::FromRawFd;
    let mut b = CString::new(template)?.into_bytes_with_nul();
    let fd = unsafe { libc::mkostemp(b.as_mut_ptr() as *mut libc::c_char, libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    b.pop();
    Ok((String::from_utf8_lossy(&b).into_owned(), unsafe { fs::File::from_raw_fd(fd) }))
}

/// rename(2) that never replaces anything: `mv A B` where B must not be there (mv would move A into a folder B, or over a file B).
pub fn rename_new(from: &str, to: &str) -> io::Result<()> {
    let (a, b) = (CString::new(from)?, CString::new(to)?);
    let r = unsafe { libc::renameat2(libc::AT_FDCWD, a.as_ptr(), libc::AT_FDCWD, b.as_ptr(), libc::RENAME_NOREPLACE) };
    if r == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// The files A and B, which are both there, each under the other's name.
pub fn rename_exchange(a: &str, b: &str) -> io::Result<()> {
    let (a, b) = (CString::new(a)?, CString::new(b)?);
    match unsafe { libc::renameat2(libc::AT_FDCWD, a.as_ptr(), libc::AT_FDCWD, b.as_ptr(), libc::RENAME_EXCHANGE) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

/// n random bytes from the kernel as 2n hex digits (what `openssl rand -hex n` prints).
pub fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    let mut got = 0;
    while got < n {
        let r = unsafe { libc::getrandom(b[got..].as_mut_ptr() as *mut libc::c_void, n - got, 0) };
        if r > 0 {
            got += r as usize;
        } else if io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            // no randomness at all: stop rather than hand out a weak token
            panic!("getrandom failed");
        }
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

// ---- order of names

fn collate_init() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| unsafe {
        libc::setlocale(libc::LC_COLLATE, c"".as_ptr());
    });
}

/// The order of the locale (LC_ALL, LC_COLLATE, LANG), as bash sorts a glob's names and as ls and sort order lines; equal ones
/// by their bytes.
pub fn collate(a: &str, b: &str) -> std::cmp::Ordering {
    collate_init();
    let (ca, cb) = (CString::new(a).unwrap_or_default(), CString::new(b).unwrap_or_default());
    let r = unsafe { libc::strcoll(ca.as_ptr(), cb.as_ptr()) };
    r.cmp(&0).then_with(|| a.as_bytes().cmp(b.as_bytes()))
}

/// `DIR/PATTERN` as bash expands it, the pattern given as a test on each name: the names (not those starting with a dot), in
/// bash's order, as DIR/NAME. A folder that cannot be read gives none.
pub fn glob(dir: &str, test: impl Fn(&str) -> bool) -> Vec<String> {
    let mut names: Vec<String> = match fs::read_dir(if dir.is_empty() { "/" } else { dir }) {
        Ok(rd) => rd
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !n.starts_with('.') && test(n))
            .collect(),
        Err(_) => vec![],
    };
    names.sort_by(|a, b| collate(a, b));
    names.into_iter().map(|n| format!("{dir}/{n}")).collect()
}

// ---- time

/// `date +FORMAT` in local time.
pub fn date(fmt: &str) -> String {
    crate::py::strftime(fmt)
}

/// `date -Is`: 2026-11-11T08:30:00-07:00
pub fn date_iso() -> String {
    let z = date("%z");
    let z = if z.len() == 5 { format!("{}:{}", &z[..3], &z[3..]) } else { z };
    format!("{}{z}", date("%Y-%m-%dT%H:%M:%S"))
}

// ---- small checks

/// Only ASCII digits, at least one ([[ $x =~ ^[0-9]+$ ]]).
pub fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())
}

/// An account's name, safe to write into sudoers and to hand to programs: a letter or `_` first, then letters, digits, `.`, `_`,
/// `-`, at most 32 bytes (^[A-Za-z_][A-Za-z0-9._-]{0,31}$).
pub fn account_name(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && (b[0].is_ascii_alphabetic() || b[0] == b'_')
        && b.iter().all(|&c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
}

/// printf '%-Ns': padded with spaces to N bytes (bash counts bytes).
pub fn pad(s: &str, n: usize) -> String {
    let mut out = s.to_string();
    while out.len() < n {
        out.push(' ');
    }
    out
}

/// A path's last part (`${p##*/}`).
pub fn base(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

/// Bytes as a path argument.
pub fn os(b: &[u8]) -> &OsStr {
    OsStr::from_bytes(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_run_alone_has_a_process_group_of_its_own() {
        // its group is its own number: what the terminal sends this program's group never reaches it
        let own = ["sh", "-c", r#"read -r pid comm state ppid pgrp rest </proc/$$/stat; [ "$pgrp" = "$$" ]"#];
        assert_eq!(run_alone(&own, Io::Null, Io::Null), 0);
        assert_ne!(run(&own, Io::Null, Io::Null), 0, "run keeps it in this program's group");
    }

    /// Run on its own (`a_step_run_alone_leaves_the_terminal_alone` starts it, in a session with a terminal).
    #[test]
    fn a_step_run_alone_at_a_terminal() {
        if std::env::var_os("LABYRINTH_TEST_TERMINAL").is_some() {
            assert!(quiet(&["stty", "-echo"]), "in the group that the terminal belongs to");
            run_alone(&["stty", "echo"], Io::Null, Io::Null);
            assert!(quiet(&["stty", "tostop"]));
            assert_eq!(run_alone(&["sh", "-c", "echo >/dev/tty"], Io::Null, Io::Null), 0);
            assert_eq!(run_alone(&["cat"], Io::Null, Io::Null), 0, "nothing is typed for it");
        }
    }

    /// The file check of FAT sets the terminal before anything else. The kernel stops a program of another group that does that, one that
    /// reads from the terminal, and one that writes to it after `stty tostop`, and then nobody lets it go on.
    #[test]
    fn a_step_run_alone_leaves_the_terminal_alone() {
        at_a_terminal("sh::tests::a_step_run_alone_at_a_terminal");
    }

    /// Run on its own at a terminal (`the_terminal_comes_back`): a shell that takes it and ends without a word to anybody.
    #[test]
    fn a_shell_that_keeps_the_terminal() {
        if std::env::var_os("LABYRINTH_TEST_TERMINAL").is_none() {
            return;
        }
        let in_front = || unsafe { libc::tcgetpgrp(0) == libc::getpgrp() };
        let shell = ["bash", "--norc", "--noprofile", "-ic", "kill -KILL $$"];
        assert!(in_front());
        assert_eq!(status(&shell), 137);
        assert!(!in_front(), "that shell takes the terminal with it");
        unsafe {
            libc::signal(libc::SIGTTOU, libc::SIG_IGN);
            libc::tcsetpgrp(0, libc::getpgrp());
            libc::signal(libc::SIGTTOU, libc::SIG_DFL);
        }
        assert_eq!(run_at_terminal(&shell), 137);
        assert!(in_front());
        // one that lives has it: this program was sent into the background
        let stays = ["bash", "--norc", "--noprofile", "-ic", "sh -c 'kill -KILL $0; sleep 5' $$; :"];
        assert_eq!(run_at_terminal(&stays), 137);
        assert!(!in_front(), "it is not taken from that one");
    }

    #[test]
    fn the_terminal_comes_back() {
        at_a_terminal("sh::tests::a_shell_that_keeps_the_terminal");
    }

    /// Runs TEST of this program at a terminal of its own.
    fn at_a_terminal(test: &str) {
        use std::os::fd::FromRawFd;
        let (mut ours, mut theirs, none) = (0, 0, std::ptr::null_mut::<libc::c_void>());
        if unsafe { libc::openpty(&mut ours, &mut theirs, none.cast(), none.cast(), none.cast()) } != 0 {
            println!("skipped: no terminal can be made here");
            return;
        }
        let (_ours, theirs) = unsafe { (fs::File::from_raw_fd(ours), fs::File::from_raw_fd(theirs)) };
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.args(["--exact", test, "--test-threads=1"]).env("LABYRINTH_TEST_TERMINAL", "1");
        c.stdin(theirs).stdout(Stdio::null()).stderr(Stdio::null());
        let own_session = || match unsafe { (libc::setsid(), libc::ioctl(0, libc::TIOCSCTTY, 0)) } {
            (-1, _) | (_, -1) => Err(io::Error::last_os_error()),
            _ => Ok(()),
        };
        let mut c = unsafe { c.pre_exec(own_session) }.spawn().unwrap();
        let mut tries = 0..1000;
        let ended = loop {
            match c.try_wait().unwrap() {
                None if tries.next().is_some() => std::thread::sleep(std::time::Duration::from_millis(20)),
                ended => break ended,
            }
        };
        // (the end of a session ends what is stopped in it)
        let _ = c.kill();
        let _ = c.wait();
        assert!(ended.is_some_and(|end| end.success()), "{ended:?}");
    }

    /// Run on its own (`a_question_ends_at_a_signal_and_at_the_end_of_the_input` starts it): asks until nothing is answered.
    #[test]
    fn questions_and_their_answers() {
        if std::env::var_os("LABYRINTH_TEST_ANSWER").is_none() {
            return;
        }
        catch_signals();
        eprintln!("{}", unsafe { libc::gettid() });
        while let Some(text) = answer() {
            eprintln!("<{text}>");
        }
        eprintln!("no answer, {}", interrupted());
    }

    #[test]
    fn a_question_ends_at_a_signal_and_at_the_end_of_the_input() {
        use std::io::{BufRead, BufReader};
        for (typed, signal, said) in [
            (" yes \n\nno", None, vec!["<yes>", "<>", "<no>", "no answer, false"]),
            ("yes\n", Some(libc::SIGINT), vec!["<yes>", "no answer, true"]),
            ("yes\n", Some(libc::SIGHUP), vec!["<yes>", "no answer, true"]),
        ] {
            let mut asks = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "sh::tests::questions_and_their_answers", "--nocapture", "--test-threads=1"])
                .env("LABYRINTH_TEST_ANSWER", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let mut input = asks.stdin.take();
            input.as_mut().unwrap().write_all(typed.as_bytes()).unwrap();
            let mut lines = BufReader::new(asks.stderr.take().unwrap()).lines().map(Result::unwrap);
            // (a program's only thread asks, and in a test it is another one)
            let asking: i32 = lines.next().unwrap().parse().unwrap();
            let mut got = vec![];
            if let Some(signal) = signal {
                got.extend(lines.next());
                // (again, for one that comes right before it reads)
                for _ in 0..500 {
                    unsafe { libc::syscall(libc::SYS_tgkill, asks.id() as i32, asking, signal) };
                    if asks.try_wait().unwrap().is_some() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                assert!(asks.try_wait().unwrap().is_some(), "it still asks, and only the end of the input will end it");
            }
            drop(input);
            got.extend(lines);
            assert_eq!(got, said);
            assert!(asks.wait().unwrap().success());
        }
    }

    /// Run on its own (`a_program_not_started_is_said_even_where_standard_error_fails` starts it, with standard error on
    /// /dev/full): saying that a program cannot be started does not end this one.
    #[test]
    fn a_program_not_started_with_standard_error_failing() {
        if std::env::var_os("LABYRINTH_TEST_STDERR_FULL").is_none() {
            return;
        }
        assert_eq!(run(&["/nonexistent/labyrinth-test-program"], Io::Null, Io::Inherit), 127);
        assert_eq!(run_alone(&["/nonexistent/labyrinth-test-program"], Io::Null, Io::Inherit), 127);
    }

    #[test]
    fn a_program_not_started_is_said_even_where_standard_error_fails() {
        // writes to /dev/full fail (ENOSPC), as writes to a terminal that is gone fail (EIO): eprintln! would panic there
        let full = fs::OpenOptions::new().write(true).open("/dev/full").unwrap();
        let out = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "sh::tests::a_program_not_started_with_standard_error_failing", "--nocapture", "--test-threads=1"])
            .env("LABYRINTH_TEST_STDERR_FULL", "1")
            .stdout(Stdio::piped())
            .stderr(full)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && said.contains("1 passed"), "{}: {said}", out.status);
    }

    #[test]
    fn a_process_is_found_by_the_kernels_name_for_it() {
        let shell = |script: &str| Command::new("sh").args(["-c", script, "labyrinth-named"]).stdin(Stdio::piped()).spawn().unwrap();
        // one that is called so, and one that has it among its words alone
        let mut two = [shell("printf labyrinth-named > /proc/$$/comm; read -r x"), shell("read -r x")];
        let start = std::time::Instant::now();
        while named("labyrinth-named").is_empty() && start.elapsed().as_secs() < 20 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(named("labyrinth-named"), [two[0].id().to_string()]);
        assert!(named("labyrinth-name").is_empty(), "the whole name");
        two.iter_mut().for_each(|c| {
            drop(c.stdin.take());
            c.wait().unwrap();
        });
        assert!(named("labyrinth-named").is_empty());
    }

    #[test]
    fn installed_packages_from_one_query() {
        let out = b"steam 1.0.0.85-1\nnvidia-utils 580.1-1\nsomething-else 1\n";
        let have = installed_in(&["steam", "nvidia-utils", "asusctl"], out);
        assert_eq!(have.into_iter().collect::<Vec<_>>(), ["nvidia-utils", "steam"], "only the names asked, found ones only");
        assert!(installed(&[]).is_empty(), "nothing asked, nothing run");
    }

    #[test]
    fn lines_like_sed() {
        assert_eq!(lines(b""), Vec::<&[u8]>::new());
        assert_eq!(lines(b"a\nb"), vec![&b"a"[..], b"b"]);
        assert_eq!(lines(b"a\n\n"), vec![&b"a"[..], b""]);
    }

    #[test]
    fn tails() {
        assert_eq!(tail(b"1\n2\n3\n4\n5\n6\n7", 5), b"3\n4\n5\n6\n7");
        assert_eq!(tail(b"1\n2\n3\n4\n5\n6\n", 5), b"2\n3\n4\n5\n6\n");
        assert_eq!(tail(b"a\nb\n", 3), b"a\nb\n");
        assert_eq!(tail(b"", 3), b"");
    }

    #[test]
    fn substitution_strips_trailing_newlines_and_nuls() {
        assert_eq!(subst(b"a\0b\n\n"), "ab");
        assert_eq!(subst(b"\n a \n"), "\n a ");
    }

    #[test]
    fn sed_keeps_a_last_line_without_newline_and_the_mode() {
        let t = crate::testutil::TempDir::new();
        let d = t.p("");
        let d = d.trim_end_matches('/');
        let p = format!("{d}/f");
        fs::write(&p, "A=1\nB=2").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o640)).unwrap();
        assert!(sed_i(&p, |l| l.starts_with(b"B=").then(|| b"B=3".to_vec())).unwrap());
        assert_eq!(fs::read_to_string(&p).unwrap(), "A=1\nB=3");
        assert_eq!(fs::metadata(&p).unwrap().mode() & 0o777, 0o640);
        assert!(!sed_i(&p, |_| None).unwrap());
    }

    #[test]
    fn append_line_starts_a_new_line() {
        let t = crate::testutil::TempDir::new();
        let d = t.p("");
        let d = d.trim_end_matches('/');
        let p = format!("{d}/f");
        fs::write(&p, "A=1").unwrap();
        append_line(&p, "B=2").unwrap();
        append_line(&p, "C=3").unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "A=1\nB=2\nC=3\n");
    }

    #[test]
    fn install_dir_sets_mode_on_an_existing_folder() {
        let t = crate::testutil::TempDir::new();
        let d = t.p("");
        let d = d.trim_end_matches('/');
        let p = format!("{d}/a/b");
        install_dir(&p, 0o750, None).unwrap();
        assert_eq!(fs::metadata(format!("{d}/a")).unwrap().mode() & 0o777, 0o755);
        assert_eq!(fs::metadata(&p).unwrap().mode() & 0o777, 0o750);
        fs::set_permissions(&p, fs::Permissions::from_mode(0o700)).unwrap();
        install_dir(&p, 0o755, None).unwrap();
        assert_eq!(fs::metadata(&p).unwrap().mode() & 0o777, 0o755);
    }

    #[test]
    fn rename_new_never_moves_into_a_folder() {
        let t = crate::testutil::TempDir::new();
        let d = t.p("");
        let d = d.trim_end_matches('/');
        fs::create_dir(format!("{d}/a")).unwrap();
        fs::create_dir(format!("{d}/b")).unwrap();
        assert!(rename_new(&format!("{d}/a"), &format!("{d}/b")).is_err());
        assert!(is_dir(&format!("{d}/a")) && !exists(&format!("{d}/b/a")));
        rename_new(&format!("{d}/a"), &format!("{d}/c")).unwrap();
        assert!(is_dir(&format!("{d}/c")));
    }

    #[test]
    fn account_names() {
        for ok in ["owner", "claude-agent", "a_b", "x1", "_x", "A.b"] {
            assert!(account_name(ok), "{ok}");
        }
        for bad in ["", "-x", ".x", "1000", "a b", "a\nb", "ALL,x", "a:b", "%wheel", "m$", &"a".repeat(33)] {
            assert!(!account_name(bad), "{bad:?}");
        }
    }

    /// No program a person starts by hand tells them to use sudo, in what it prints or in its usage text (LAB-152): a
    /// Labyrinth OS 1.1 install has none until it takes labyrinth-sudo-rs, and run0 is on all of them. The engineering
    /// agent's programs are built on sudo's rules, so theirs may.
    #[test]
    fn what_needs_root_names_run0_never_sudo() {
        fn files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()) {
                if entry.is_dir() {
                    files(&entry, out);
                } else if matches!(entry.extension().and_then(|e| e.to_str()), Some("rs" | "txt")) {
                    out.push(entry);
                }
            }
        }
        assert_eq!(needs_root(), "needs root: run it with run0");
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut all = Vec::new();
        files(&src, &mut all);
        let (mut read, mut told) = (0, Vec::new());
        for file in all {
            let name = file.strip_prefix(&src).unwrap().to_str().unwrap().replace('\\', "/");
            // the agent's programs and their usage texts; this file, which says why
            if name.starts_with("agent") || name.starts_with("doc/labyrinth-agent") || name == "sh.rs" {
                continue;
            }
            read += 1;
            for (n, line) in std::fs::read_to_string(&file).unwrap().lines().enumerate() {
                let line = line.to_lowercase();
                if line.contains("with sudo") || line.contains("sudo labyrinth-") {
                    told.push(format!("{name}:{}: {}", n + 1, line.trim()));
                }
            }
        }
        assert!(read > 40, "the sources were read: {read}");
        assert!(told.is_empty(), "these tell a person to use sudo:\n{}", told.join("\n"));
    }
}
