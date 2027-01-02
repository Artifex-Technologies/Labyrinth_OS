//! labyrinth-selfcheck's AppArmor line, and `labyrinth-selfcheck --fix-apparmor`, one of the two steps of the program that change
//! something.
//!
//! The line (LAB-11, LAB-94): AppArmor on or off; on, how many profiles are loaded in each mode, and a warning for a profile
//! in enforce mode that is not on Labyrinth's list of enforcing profiles ([`ENFORCE_ALLOWED`]). Labyrinth loads every profile
//! of the apparmor package that would enforce in complain mode instead (a link for each in /etc/apparmor.d/force-complain),
//! or not at all when it does not bring the profile's program (a link in /etc/apparmor.d/disable); the links are
//! labyrinth-system-files', tests/test_apparmor_profiles.py lists them from the package. One moved back to enforce goes on
//! that list.
//!
//! The fix (LAB-96): an install made before the kernel word was in the installer's kernel options never gets it, since
//! updates do not touch the kernel's command line. As root, `--fix-apparmor` puts [`APPARMOR_WORD`] on it and says to
//! restart. On systemd-boot (a system with the installer's /etc/kernel/cmdline, `boot::Loader`) the word goes into a
//! drop-in of its own, [`DROP_IN`] in /etc/cmdline.d (/etc/kernel/cmdline is the installer's), and `mkinitcpio -P`
//! has the unified kernel images made again with it (labyrinth-boot-keeper makes them, and signs them when the Secure Boot
//! keys are there); each must then carry the system's whole line. On GRUB it goes at the end of GRUB_CMDLINE_LINUX_DEFAULT in
//! /etc/default/grub (every other word and line as it was), and grub-mkconfig writes GRUB's menu. A word that keeps AppArmor off
//! (apparmor=0, another lsm= list) is somebody's own: it is taken out of the file that has it only after a yes (LAB-101). The fix
//! refuses, and changes nothing, when the line is not one it can read for certain, or when a list has a module that the word would
//! leave out.

use std::ops::Range;

use super::kernel_line::{self, write_menu};
use super::Status;
use crate::boot::{self, at, Loader};
use crate::sh;

/// A line of grub.cfg that starts a menu entry (`^[[:space:]]*menuentry `).
pub(super) fn menuentry(line: &[u8]) -> bool {
    sh::lstrip(line).starts_with(b"menuentry ")
}

/// Whether an entry of GRUB's menu (grub.cfg's `text`) starts a kernel with [`APPARMOR_WORD`] and no word that is [`in_the_way`]:
/// grub-mkconfig reads more than /etc/default/grub. A menu that starts no kernel itself says nothing about it.
fn menu_has_word(text: &[u8]) -> bool {
    let mut lines =
        text.split(|&c| c == b'\n').map(sh::lstrip).filter(|l| l.starts_with(b"linux ") || l.starts_with(b"linux\t")).peekable();
    lines.peek().is_none() || lines.any(|l| words(l).into_iter().any(|w| &l[w] == APPARMOR_WORD.as_bytes()) && take_out(l).1.is_empty())
}

/// The kernel word that switches AppArmor on (linux-cachyos builds it in but leaves it out of its list); it is on the medium's
/// boot entries and in the installer's kernel options (labyrinth-installer.conf).
pub const APPARMOR_WORD: &str = "lsm=landlock,lockdown,yama,integrity,apparmor,bpf";

/// The command that puts it on an installed system's kernel command line.
pub const FIX: &str = "run0 labyrinth-selfcheck --fix-apparmor";

/// The fix's drop-in on systemd-boot, in /etc/cmdline.d.
pub const DROP_IN: &str = "labyrinth-apparmor.conf";

/// Labyrinth's list of profiles allowed to enforce: a profile's full name, which also covers its child profiles and hats
/// (`name//child`). Empty: every profile still starts in complain mode.
pub const ENFORCE_ALLOWED: &[&str] = &[];

/// Security modules a kernel runs whatever its lsm= list says (capability first, IMA and EVM last): the word leaves none out.
const ALWAYS_ON: [&str; 3] = ["capability", "ima", "evm"];

/// How many names of enforcing profiles the line names before "and N more".
const NAMED: usize = 5;

/// AppArmor's own switch and the kernel's list of active security modules, read from `sys` (/sys): (built in, on).
fn state(sys: &str) -> (bool, bool) {
    let read = |p: &str| std::fs::read_to_string(format!("{sys}/{p}")).unwrap_or_default();
    let module = read("module/apparmor/parameters/enabled");
    let listed = read("kernel/security/lsm").trim().split(',').any(|m| m == "apparmor");
    (!module.is_empty(), module.trim() == "Y" && listed)
}

/// The AppArmor line, read from `sys` (/sys): on when its module says Y and it is in the kernel's list of active security
/// modules, then how many profiles are loaded in each mode. Off is a warning that names the fix; so is a profile in enforce mode
/// that is not on [`ENFORCE_ALLOWED`].
pub fn apparmor(sys: &str) -> (Status, String) {
    let (built_in, on) = state(sys);
    if !built_in {
        return (Status::Warn, "this kernel has no AppArmor".into());
    }
    if !on {
        return (Status::Warn, format!("off: {FIX} adds {APPARMOR_WORD} to the kernel's command line. Restart afterwards"));
    }
    let Some(loaded) = profiles(&format!("{sys}/kernel/security/apparmor/policy/profiles")) else {
        return (Status::Ok, "on (couldn't read its profiles)".into());
    };
    if loaded.is_empty() {
        return (Status::Warn, "on, but no profiles are loaded: sudo systemctl enable --now apparmor.service".into());
    }
    let count = |m: &str| loaded.iter().filter(|(_, mode)| mode == m).count();
    let (enforce, complain) = (count("enforce"), count("complain"));
    let other = loaded.len() - enforce - complain;
    let other = if other > 0 { format!(", {other} in other modes") } else { String::new() };
    let counts = format!("on: {enforce} profiles in enforce mode, {complain} in complain mode{other}");
    let mut stray: Vec<&str> = loaded.iter().filter(|(n, m)| m == "enforce" && !allowed(n)).map(|(n, _)| n.as_str()).collect();
    if stray.is_empty() {
        return (Status::Ok, counts);
    }
    stray.sort_unstable();
    let more = if stray.len() > NAMED { format!(" and {} more", stray.len() - NAMED) } else { String::new() };
    let names = stray[..stray.len().min(NAMED)].join(", ");
    (
        Status::Warn,
        format!(
            "{counts}; enforcing but not on Labyrinth's list: {names}{more} (a link in /etc/apparmor.d/force-complain \
             loads a profile in complain mode from the next start)"
        ),
    )
}

/// On [`ENFORCE_ALLOWED`], itself or as a child of a profile there.
fn allowed(name: &str) -> bool {
    ENFORCE_ALLOWED.iter().any(|a| name == *a || name.strip_prefix(a).is_some_and(|rest| rest.starts_with("//")))
}

/// The loaded profiles under `dir` (AppArmor's policy/profiles: a folder per profile with its `name` and `mode` files, its
/// child profiles in its own `profiles` folder) as (name, mode); None when `dir` cannot be read. Read there because
/// apparmor/profiles, the one list of them all, is root's only. A profile without a name file goes by its folder's name.
fn profiles(dir: &str) -> Option<Vec<(String, String)>> {
    let mut out = vec![];
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let p = e.path();
        let Ok(mode) = std::fs::read_to_string(p.join("mode")) else { continue };
        let name = std::fs::read_to_string(p.join("name"))
            .map(|n| n.trim_end_matches('\n').to_string())
            .unwrap_or_else(|_| e.file_name().to_string_lossy().into_owned());
        out.push((name, mode.trim().to_string()));
        if let Some(children) = profiles(&p.join("profiles").to_string_lossy()) {
            out.extend(children);
        }
    }
    Some(out)
}

/// The words of a kernel command line as the kernel splits them (a blank inside "..." is part of its word), as places in LINE.
pub(super) fn words(line: &[u8]) -> Vec<Range<usize>> {
    let (mut out, mut start, mut quoted) = (vec![], None, false);
    for (i, &c) in line.iter().enumerate() {
        if sh::space(c) && !quoted {
            out.extend(start.take().map(|s| s..i));
        } else {
            start.get_or_insert(i);
            quoted ^= c == b'"';
        }
    }
    out.extend(start.map(|s| s..line.len()));
    out
}

/// A word that keeps AppArmor off: its own switch at 0 (`apparmor=`, or the module's `apparmor.enabled=`), or an `lsm=` list that
/// is not [`APPARMOR_WORD`]'s. (security= is none: the kernel ignores it beside an lsm= list.)
fn in_the_way(word: &str) -> bool {
    let word = word.replace('"', "");
    match word.split_once('=') {
        Some(("apparmor", v)) => !v.is_empty() && v.strip_prefix("0x").unwrap_or(v).bytes().all(|c| c == b'0'),
        Some(("apparmor.enabled", v)) => v.starts_with(['0', 'n', 'N', 'f', 'F', 'd', 'D']) || v.to_ascii_lowercase().starts_with("of"),
        Some(("lsm", _)) => word != APPARMOR_WORD,
        _ => false,
    }
}

/// LINE without the words that are [`in_the_way`], each with the blanks before it (the first with those after it), and these words.
/// (A blank stays before a # that would come first: mkinitcpio takes a line that starts with one for a comment.)
fn take_out(line: &[u8]) -> (Vec<u8>, Vec<String>) {
    let (mut out, mut took) = (line.to_vec(), vec![]);
    for w in words(line).into_iter().rev() {
        let word = String::from_utf8_lossy(&line[w.clone()]).into_owned();
        if !in_the_way(&word) {
            continue;
        }
        let before = line[..w.start].iter().rposition(|&c| !sh::space(c)).map_or(0, |i| i + 1);
        let after = if before == 0 { out[w.end..].iter().take_while(|&&c| sh::space(c)).count() } else { 0 };
        let end = w.end + after;
        out.drain(before..if before == 0 && after > 0 && out.get(end) == Some(&b'#') { end - 1 } else { end });
        took.insert(0, word);
    }
    (out, took)
}

/// A word taken out, and where it was.
type Took = (String, String);

/// What the fix does to /etc/default/grub's text.
#[derive(Debug, PartialEq, Eq)]
pub struct GrubEdit {
    text: Vec<u8>,
    /// [`APPARMOR_WORD`] was not there, and is now
    added: bool,
    took: Vec<Took>,
}

/// The value of NAME in /etc/default/grub's `lines`: its line and its place there, without its quotes. Err: why it cannot be read
/// for certain, which takes one assignment (not commented out), its value in quotes on that line, no shell expansion in it, and
/// nothing after it but a comment.
pub(super) fn grub_value(lines: &[&[u8]], name: &str) -> Result<(usize, Range<usize>), String> {
    let key = format!("{name}=");
    let at: Vec<usize> = (0..lines.len()).filter(|&i| sh::lstrip(lines[i]).starts_with(key.as_bytes())).collect();
    let i = match at[..] {
        [] => return Err(format!("it has no {name} line")),
        [i] => i,
        _ => return Err(format!("{name} is set on more than one line")),
    };
    let line = lines[i];
    let start = line.len() - sh::lstrip(line).len() + key.len() + 1;
    let Some(&q) = line.get(start - 1).filter(|&&c| c == b'"' || c == b'\'') else {
        return Err(format!("{name}'s value isn't in quotes"));
    };
    let Some(len) = line[start..].iter().position(|&c| c == q) else {
        return Err(format!("{name}'s value doesn't end on its own line"));
    };
    let (value, after) = (&line[start..start + len], sh::lstrip(&line[start + len + 1..]));
    if q == b'"' && value.iter().any(|c| matches!(c, b'$' | b'`' | b'\\')) {
        return Err(format!("{name}'s value uses the shell's $, ` or \\"));
    }
    if !after.is_empty() && !after.starts_with(b"#") {
        return Err(format!("{name}'s line goes on after its value"));
    }
    if std::str::from_utf8(value).is_err() {
        return Err(format!("{name}'s value isn't text"));
    }
    Ok((i, start..start + len))
}

/// /etc/default/grub's `text` with the words that are [`in_the_way`] taken out of GRUB_CMDLINE_LINUX and
/// GRUB_CMDLINE_LINUX_DEFAULT (GRUB's menu gives the kernel the first, then the second), and [`APPARMOR_WORD`] at the end of the
/// second unless one of them has it; every other byte stays. Err: why not. The second has to be a line it can read for certain
/// ([`grub_value`]); the first, and any other line, only when it has such a word.
pub fn edit_grub(text: &[u8]) -> Result<GrubEdit, String> {
    const DEFAULT: &str = "GRUB_CMDLINE_LINUX_DEFAULT";
    const LINUX: &str = "GRUB_CMDLINE_LINUX";
    let lines: Vec<&[u8]> = text.split_inclusive(|&c| c == b'\n').collect();
    let mut read = vec![(DEFAULT, grub_value(&lines, DEFAULT)?)];
    read.extend(grub_value(&lines, LINUX).ok().map(|v| (LINUX, v)));
    for (i, line) in lines.iter().enumerate() {
        // (the words of a recovery entry are its own)
        let skipped = [&b"#"[..], b"GRUB_CMDLINE_LINUX_RECOVERY="].iter().any(|p| sh::lstrip(line).starts_with(p));
        if skipped || read.iter().any(|(_, (at, _))| *at == i) {
            continue;
        }
        let line = String::from_utf8_lossy(line);
        let mut parts = line.split(|c: char| c.is_ascii_whitespace() || c == '"' || c == '\'');
        // (NAME=apparmor=0 without quotes too)
        if let Some(w) = parts.find_map(|w| [Some(w), w.split_once('=').map(|x| x.1)].into_iter().flatten().find(|w| in_the_way(w))) {
            return Err(format!("line {} has {w}, but can't be read for certain: remove that by hand", i + 1));
        }
    }
    let has_word = |(i, at): &(usize, Range<usize>)| {
        let value = &lines[*i][at.clone()];
        words(value).into_iter().any(|w| &value[w] == APPARMOR_WORD.as_bytes())
    };
    let added = !read.iter().any(|(_, v)| has_word(v));
    let mut new: Vec<Vec<u8>> = lines.iter().map(|l| l.to_vec()).collect();
    let mut took = vec![];
    for (name, (i, at)) in read {
        let (mut value, out) = take_out(&lines[i][at.clone()]);
        took.extend(out.into_iter().map(|w| (w, name.to_string())));
        if added && name == DEFAULT {
            if value.last().is_some_and(|&c| !sh::space(c)) {
                value.push(b' ');
            }
            value.extend_from_slice(APPARMOR_WORD.as_bytes());
        }
        new[i].splice(at, value);
    }
    Ok(GrubEdit { text: new.concat(), added, took })
}

/// The security modules the running kernel has (`lsm`, /sys/kernel/security/lsm) that the word would leave out.
pub fn left_out(lsm: &str) -> Vec<String> {
    let kept: Vec<&str> = APPARMOR_WORD["lsm=".len()..].split(',').collect();
    lsm.trim().split(',').filter(|m| !m.is_empty() && !kept.contains(m) && !ALWAYS_ON.contains(m)).map(String::from).collect()
}

/// What to do about DROPPED, modules that [`APPARMOR_WORD`] would leave out. (The kernel runs one of AppArmor, SELinux and Smack, the
/// first in its list.)
fn by_hand(dropped: &[String]) -> String {
    match dropped.iter().find(|m| ["selinux", "smack"].contains(&m.as_str())) {
        Some(other) => format!("the kernel runs either {other} or AppArmor, never both; nothing changed"),
        None => "add apparmor to that list by hand; nothing changed".into(),
    }
}

/// `> P` by a new file beside it renamed over it, with P's mode: never half written.
pub(super) fn replace(p: &str, data: &[u8]) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(p)?.permissions().mode() & 0o7777;
    let tmp = format!("{p}.labyrinth-new");
    let r = (|| {
        sh::write(&tmp, data)?;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode))?;
        std::fs::rename(&tmp, p)
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

/// The programs the fix runs (grub-mkconfig, mkinitcpio), with their arguments: the exit code.
pub type Run<'a> = &'a mut dyn FnMut(&[&str]) -> i32;

/// A question for whoever runs the fix: whether the answer was yes.
pub type Ask<'a> = &'a mut dyn FnMut(&str) -> bool;

/// "apparmor=0 out of GRUB_CMDLINE_LINUX and lsm=yama out of ..."
fn out_of(took: &[Took]) -> String {
    took.iter().map(|(word, from)| format!("{word} out of {from}")).collect::<Vec<_>>().join(" and ")
}

/// The yes that taking the words TOOK out needs (none for none): somebody put them there. Err: why nothing is changed. An lsm= list
/// with a module that [`APPARMOR_WORD`] would leave out is refused without a question.
fn may_take(took: &[Took], ask: Ask) -> Result<(), String> {
    for (word, from) in took {
        let dropped = word.replace('"', "").strip_prefix("lsm=").map(left_out).unwrap_or_default();
        if !dropped.is_empty() {
            return Err(format!(
                "{word} in {from} also names {}, which {APPARMOR_WORD} would leave out: {}",
                dropped.join(", "),
                by_hand(&dropped)
            ));
        }
    }
    let listed: String = took.iter().map(|(word, from)| format!("  {word} in {from}\n")).collect();
    let question = format!(
        "The kernel's command line turns AppArmor off, or has a different list of security modules:\n{listed}Remove that and use \
         {APPARMOR_WORD} instead? [y/N] "
    );
    if took.is_empty() || ask(&question) {
        return Ok(());
    }
    Err(format!("AppArmor can't be turned on without taking {}, and that needs a yes in a terminal; nothing changed", out_of(took)))
}

/// The fix on the system under `root` ("" for this one: its /sys, /proc/cmdline, the apparmor package and its service's link;
/// on systemd-boot its /etc/kernel/cmdline, /etc/cmdline.d and presets, on GRUB its /etc/default/grub and
/// /boot/grub/grub.cfg), with `run` starting grub-mkconfig or mkinitcpio and `ask` putting the question before a word is
/// taken out. Ok: what was done (or that nothing was needed); Err: why nothing was changed, or what is left to do.
pub fn fix(root: &str, run: Run, ask: Ask) -> Result<String, String> {
    let sys = format!("{root}/sys");
    match state(&sys) {
        (false, _) => return Err("this kernel has no AppArmor built in; nothing changed".into()),
        (true, true) => return Ok("AppArmor is already on; nothing changed".into()),
        (true, false) => {}
    }
    if let Some(why) = kernel_line::not_now(root) {
        return Err(format!("{why}; nothing changed"));
    }
    if !sh::exists(&format!("{root}/usr/bin/apparmor_parser")) {
        return Err("the apparmor package isn't installed: sudo pacman -S --needed apparmor, then run this again; nothing changed".into());
    }
    let dropped = left_out(&std::fs::read_to_string(format!("{sys}/kernel/security/lsm")).unwrap_or_default());
    if !dropped.is_empty() {
        return Err(format!("the kernel also runs {}, which {APPARMOR_WORD} would leave out: {}", dropped.join(", "), by_hand(&dropped)));
    }
    let mut done = match Loader::of(root) {
        Loader::SystemdBoot => fix_drop_in(root, run, ask)?,
        Loader::Grub => fix_grub(root, run, ask)?,
    };
    done.push_str(". Restart to turn AppArmor on.");
    if std::fs::symlink_metadata(format!("{root}/etc/systemd/system/multi-user.target.wants/apparmor.service")).is_err() {
        done.push_str("\napparmor.service isn't turned on, so no profiles would load: sudo systemctl enable apparmor.service");
    }
    Ok(done)
}

/// The word already on this start's kernel line, with none that is [`in_the_way`], while AppArmor is off: writing it again would not
/// help.
fn still_off(root: &str) -> Result<(), String> {
    let cmdline = std::fs::read_to_string(format!("{root}/proc/cmdline")).unwrap_or_default();
    if cmdline.split_whitespace().any(|w| w == APPARMOR_WORD) && take_out(cmdline.as_bytes()).1.is_empty() {
        return Err(format!(
            "your computer started with {APPARMOR_WORD}, but AppArmor is still off: see journalctl -k -g apparmor; nothing changed"
        ));
    }
    Ok(())
}

/// The fix on systemd-boot: the words that are [`in_the_way`] out of the files whose lines mkinitcpio merges (`boot::cmdline_files`;
/// the installer's /etc/kernel/cmdline is written for nothing else) after a yes, and [`APPARMOR_WORD`] in /etc/cmdline.d/[`DROP_IN`]
/// unless the merged line has it already; then `mkinitcpio -P`, after which every preset's UKI must carry the whole line. Once the
/// files are written they stay, also when the build fails: the line is what the system is to have, and the next build that succeeds
/// puts it into the images.
fn fix_drop_in(root: &str, run: Run, ask: Ask) -> Result<String, String> {
    let unread = |e: std::io::Error| format!("couldn't read the kernel's command line ({e}); nothing changed");
    let line = boot::cmdline(root).map_err(unread)?;
    let (mut took, mut files) = (vec![], vec![]);
    for name in boot::cmdline_files(root).map_err(unread)? {
        let old = std::fs::read(at(root, &name)).map_err(unread)?;
        let mut new = vec![];
        for l in old.split_inclusive(|&c| c == b'\n') {
            let (kept, out) = if l.starts_with(b"#") { (l.to_vec(), vec![]) } else { take_out(l) };
            new.extend(kept);
            took.extend(out.into_iter().map(|w| (w, name.clone())));
        }
        if new != old {
            files.push((at(root, &name), old, new));
        }
    }
    may_take(&took, ask)?;
    let added = !line.split_whitespace().any(|w| w == APPARMOR_WORD);
    if !added && took.is_empty() {
        still_off(root)?;
    }
    let file = format!("{}/{DROP_IN}", boot::CMDLINE_D);
    let mut written = Ok(());
    for (i, (path, _, new)) in files.iter().enumerate() {
        written = replace(path, new).map_err(|e| (i, format!("couldn't write {path} ({e})")));
        if written.is_err() {
            break;
        }
    }
    if added && written.is_ok() {
        // (somebody may have put more into it)
        let mut text = std::fs::read_to_string(at(root, &file)).unwrap_or_default().trim_end().to_string();
        if text.is_empty() {
            text = "# labyrinth-selfcheck --fix-apparmor: the kernel's security modules, AppArmor among them".into();
        }
        text.push_str(&format!("\n{APPARMOR_WORD}\n"));
        written = boot::cmdline_drop_in(root, DROP_IN, &text).map_err(|e| (files.len(), format!("couldn't write {file} ({e})")));
    }
    if let Err((n, why)) = written {
        let lost: Vec<&str> = files[..n].iter().filter(|(p, old, _)| replace(p, old).is_err()).map(|(p, ..)| p.as_str()).collect();
        return Err(match lost[..] {
            [] => format!("{why}; nothing changed"),
            _ => format!("{why}, and {} couldn't be put back: it has lost {}", lost.join(", "), out_of(&took)),
        });
    }
    let mut kept = if took.is_empty() { String::new() } else { format!("; {} now", out_of(&took)) };
    if added {
        kept.push_str(&format!("; {file} has {APPARMOR_WORD} now"));
    }
    let code = run(&["mkinitcpio", "-P"]);
    let carried = boot::ukis_carry_cmdline(root);
    if code != 0 {
        return Err(match carried {
            // (An image of somebody's own preset that nothing signs is an error, and one that is made again is unsigned again. After any
            // other error an image can have the word and lack something else.)
            Ok(n) if n > 0 => format!(
                "mkinitcpio -P ended with an error (exit code {code}), but every startup image has the word{kept}. Fix what it reported \
                 and run sudo mkinitcpio -P again. If it only says that an image isn't signed, sign the image as it says instead. Then \
                 restart"
            ),
            _ => format!(
                "mkinitcpio -P failed (exit code {code}), so the startup images might not have the word{kept}. Fix what it reported, then \
                 run sudo mkinitcpio -P and restart"
            ),
        });
    }
    carried.map_err(|e| format!("after mkinitcpio -P, {e}{kept}"))?;
    let took = if took.is_empty() { String::new() } else { format!("took {}; ", out_of(&took)) };
    Ok(if added {
        format!("{took}added {APPARMOR_WORD} to the kernel's command line in {file} and rebuilt the startup images (mkinitcpio -P)")
    } else {
        format!("{took}the kernel's command line already has {APPARMOR_WORD}; rebuilt the startup images (mkinitcpio -P)")
    })
}

/// The fix on GRUB: the word on GRUB_CMDLINE_LINUX_DEFAULT, and after a yes those in its way out ([`edit_grub`]), then GRUB's menu
/// ([`write_menu`]), only with the word in it ([`menu_has_word`]); when that fails, /etc/default/grub goes back to what it was.
fn fix_grub(root: &str, run: Run, ask: Ask) -> Result<String, String> {
    let (grub, cfg) = (format!("{root}/etc/default/grub"), format!("{root}/boot/grub/grub.cfg"));
    if !sh::is_file(&cfg) {
        return Err(format!("there's no {cfg}: this system doesn't have GRUB's boot menu in the usual place; nothing changed"));
    }
    let old = std::fs::read(&grub).map_err(|e| format!("couldn't read {grub} ({e}); nothing changed"))?;
    let GrubEdit { text, added, took } = edit_grub(&old).map_err(|why| format!("{grub}: {why}; nothing changed"))?;
    may_take(&took, ask)?;
    let changed = text != old;
    if changed {
        replace(&grub, &text).map_err(|e| format!("couldn't write {grub} ({e}); nothing changed"))?;
    } else {
        still_off(root)?;
    }
    let has_word = |new: &str| match menu_has_word(&std::fs::read(new).unwrap_or_default()) {
        true => Ok(()),
        false => Err(format!(
            "no entry in the new menu has {APPARMOR_WORD} without a word that conflicts with it: check what the files in \
                              /etc/default/grub.d set"
        )),
    };
    if let Err(e) = write_menu(root, run, &has_word) {
        let back = if changed && replace(&grub, &old).is_err() {
            format!("; {grub} was changed and couldn't be put back")
        } else {
            format!("; {grub} is as it was")
        };
        return Err(format!("couldn't write {cfg} ({e}){back}"));
    }
    let took = if took.is_empty() { String::new() } else { format!("took {}; ", out_of(&took)) };
    Ok(if added {
        format!("{took}added {APPARMOR_WORD} to GRUB_CMDLINE_LINUX_DEFAULT in {grub} and wrote {cfg}")
    } else {
        format!("{took}{grub} already has {APPARMOR_WORD}; wrote {cfg} again")
    })
}

/// `labyrinth-selfcheck --fix-apparmor`: the fix on this system, as root only.
pub fn fix_main() -> i32 {
    if crate::py::geteuid() != 0 {
        eprintln!("labyrinth-selfcheck: --fix-apparmor changes the kernel's command line and the boot files, so run it as root: {FIX}");
        return 1;
    }
    // (a Ctrl+C or a closed terminal ends grub-mkconfig, and then /etc/default/grub is put back)
    sh::catch_signals();
    super::told(fix("", &mut |argv: &[&str]| sh::status(argv), &mut kernel_line::yes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    /// A made-up /sys: AppArmor's module switch, the kernel's active list and its loaded profiles (`name` and the `mode` file).
    fn sys(enabled: Option<&str>, lsm: &str, profiles: &[(&str, &str)]) -> TempDir {
        let d = TempDir::new();
        if let Some(e) = enabled {
            std::fs::create_dir_all(d.p("module/apparmor/parameters")).unwrap();
            std::fs::write(d.p("module/apparmor/parameters/enabled"), e).unwrap();
        }
        std::fs::create_dir_all(d.p("kernel/security/apparmor/policy/profiles")).unwrap();
        std::fs::write(d.p("kernel/security/lsm"), lsm).unwrap();
        for (path, mode) in profiles {
            let at = d.p(&format!("kernel/security/apparmor/policy/profiles/{path}"));
            std::fs::create_dir_all(&at).unwrap();
            std::fs::write(format!("{at}/mode"), format!("{mode}\n")).unwrap();
            // the kernel's name file: the full name, a child's with its parent's in front
            let name: Vec<&str> = path.split("/profiles/").map(|p| p.rsplit_once('.').map_or(p, |(n, _)| n)).collect();
            std::fs::write(format!("{at}/name"), format!("{}\n", name.join("//"))).unwrap();
        }
        d
    }

    const ON: &str = "capability,landlock,lockdown,yama,apparmor,bpf";
    const OFF: &str = "capability,landlock,lockdown,yama,bpf";

    #[test]
    fn a_menu_entry_line() {
        assert!(menuentry(b"menuentry 'Labyrinth OS' {") && menuentry(b" \tmenuentry 'x'"));
        assert!(!menuentry(b"submenu 'x'") && !menuentry(b"#menuentry 'x'") && !menuentry(b"menuentry_id_option=x"));
    }

    #[test]
    fn apparmor_on_counts_its_profiles_by_mode() {
        let profiles = [
            ("ping.1", "complain"),
            ("avahi-daemon.2", "complain"),
            ("vivaldi-bin.3", "unconfined"),
            ("heimdalld.4", "complain"),
            // a child profile sits in its parent's own profiles folder
            ("nvidia_modprobe.5", "complain"),
            ("nvidia_modprobe.5/profiles/kmod.6", "complain"),
        ];
        let d = sys(Some("Y\n"), ON, &profiles);
        assert_eq!(apparmor(&d.p("")), (Status::Ok, "on: 0 profiles in enforce mode, 5 in complain mode, 1 in other modes".into()));
        let d = sys(Some("Y\n"), ON, &[("ping.1", "complain"), ("heimdalld.2", "complain")]);
        assert_eq!(apparmor(&d.p("")).1, "on: 0 profiles in enforce mode, 2 in complain mode");
    }

    /// LAB-94: a profile in enforce mode that is not on Labyrinth's list is a warning, by name (the first five, then a count).
    #[test]
    fn apparmor_names_the_profiles_that_enforce_without_being_on_the_list() {
        let profiles = [
            ("ping.1", "enforce"),
            ("avahi-daemon.2", "enforce"),
            ("vivaldi-bin.3", "unconfined"),
            ("unix-chkpwd.4", "complain"),
            ("nvidia_modprobe.5", "enforce"),
            ("nvidia_modprobe.5/profiles/kmod.6", "enforce"),
            ("zgrep.7", "enforce"),
            ("traceroute.8", "enforce"),
        ];
        let d = sys(Some("Y\n"), ON, &profiles);
        let (s, detail) = apparmor(&d.p(""));
        assert_eq!(s, Status::Warn);
        assert_eq!(
            detail,
            "on: 6 profiles in enforce mode, 1 in complain mode, 1 in other modes; enforcing but not on Labyrinth's list: \
             avahi-daemon, nvidia_modprobe, nvidia_modprobe//kmod, ping, traceroute and 1 more (a link in \
             /etc/apparmor.d/force-complain loads a profile in complain mode from the next start)"
        );
        let d = sys(Some("Y\n"), ON, &[("ping.1", "enforce")]);
        assert!(apparmor(&d.p("")).1.ends_with(
            "on Labyrinth's list: ping (a link in /etc/apparmor.d/force-complain loads a profile in complain mode from the next start)"
        ));
    }

    #[test]
    fn the_list_covers_a_profile_and_its_children_only() {
        assert!(ENFORCE_ALLOWED.is_empty(), "every profile starts in complain mode until the owner moves one back (LAB-94)");
        assert!(!allowed("ping"));
    }

    #[test]
    fn apparmor_off_is_a_warning_that_names_the_fix() {
        // built into the kernel but not in its list (linux-cachyos without the word): the module says N
        let d = sys(Some("N\n"), OFF, &[]);
        assert_eq!(
            apparmor(&d.p("")),
            (
                Status::Warn,
                "off: run0 labyrinth-selfcheck --fix-apparmor adds lsm=landlock,lockdown,yama,integrity,apparmor,bpf to the kernel's \
                 command line. Restart afterwards"
                    .into()
            )
        );
        // the switch says Y but another module took its place in the list: still off
        let d = sys(Some("Y"), OFF, &[]);
        assert_eq!(apparmor(&d.p("")).0, Status::Warn);
        // a kernel without it
        let d = sys(None, OFF, &[]);
        assert_eq!(apparmor(&d.p("")), (Status::Warn, "this kernel has no AppArmor".into()));
    }

    #[test]
    fn apparmor_on_without_profiles_or_their_folder() {
        // on, but apparmor.service loaded nothing
        let d = sys(Some("Y\n"), ON, &[]);
        let (s, detail) = apparmor(&d.p(""));
        assert_eq!(s, Status::Warn);
        assert!(detail.contains("apparmor.service"), "{detail}");
        // on, and the folder cannot be read: no count, no warning
        std::fs::remove_dir_all(d.p("kernel/security/apparmor")).unwrap();
        assert_eq!(apparmor(&d.p("")), (Status::Ok, "on (couldn't read its profiles)".into()));
    }

    fn added(text: &str) -> String {
        let edit = edit_grub(text.as_bytes()).unwrap();
        assert!(edit.added && edit.took.is_empty(), "{edit:?} for {text:?}");
        String::from_utf8(edit.text).unwrap()
    }

    fn refused(text: &str) -> String {
        edit_grub(text.as_bytes()).unwrap_err()
    }

    /// Where no question is to be asked.
    fn unasked(question: &str) -> bool {
        panic!("asked: {question}")
    }

    /// LAB-96: the word goes at the end of the value; every other byte of the file stays as it was.
    #[test]
    fn the_word_goes_on_the_line_and_nothing_else_changes() {
        let grub = "# GRUB boot loader configuration\nGRUB_DEFAULT=0\n#GRUB_CMDLINE_LINUX_DEFAULT=\"old\"\n\
                    GRUB_CMDLINE_LINUX_DEFAULT=\"quiet splash nvidia_drm.modeset=1 resume=UUID=x resume_offset=1\"\n\
                    GRUB_CMDLINE_LINUX=\"\"\nGRUB_THEME=\"/usr/share/grub/themes/evodevo/theme.txt\"";
        let want = grub.replace("resume_offset=1\"", &format!("resume_offset=1 {APPARMOR_WORD}\""));
        assert_eq!(added(grub), want, "the last line keeps having no newline");
        assert_eq!(added("GRUB_CMDLINE_LINUX_DEFAULT=''\n"), format!("GRUB_CMDLINE_LINUX_DEFAULT='{APPARMOR_WORD}'\n"));
        assert_eq!(added("GRUB_CMDLINE_LINUX_DEFAULT='a \"b\" '\n"), format!("GRUB_CMDLINE_LINUX_DEFAULT='a \"b\" {APPARMOR_WORD}'\n"));
        assert_eq!(
            added("  GRUB_CMDLINE_LINUX_DEFAULT=\"q\" # mine\n"),
            format!("  GRUB_CMDLINE_LINUX_DEFAULT=\"q {APPARMOR_WORD}\" # mine\n")
        );
        // idempotent: a second run finds it there
        let there = added("GRUB_CMDLINE_LINUX_DEFAULT=\"quiet\"\n");
        assert_eq!(edit_grub(there.as_bytes()), Ok(GrubEdit { text: there.into_bytes(), added: false, took: vec![] }));
        // also on the line that the recovery entries have too
        let there = format!("GRUB_CMDLINE_LINUX=\"{APPARMOR_WORD}\"\nGRUB_CMDLINE_LINUX_DEFAULT=\"quiet\"\n");
        assert_eq!(edit_grub(there.as_bytes()), Ok(GrubEdit { text: there.into_bytes(), added: false, took: vec![] }));
    }

    #[test]
    fn a_line_it_cannot_read_for_certain_is_refused() {
        assert!(refused("GRUB_DEFAULT=0\n").contains("no GRUB_CMDLINE_LINUX_DEFAULT"));
        assert!(refused("GRUB_CMDLINE_LINUX_DEFAULT=\"a\"\nGRUB_CMDLINE_LINUX_DEFAULT=\"$GRUB_CMDLINE_LINUX_DEFAULT b\"\n")
            .contains("more than one"));
        assert!(refused("GRUB_CMDLINE_LINUX_DEFAULT=quiet\n").contains("isn't in quotes"));
        assert!(refused("GRUB_CMDLINE_LINUX_DEFAULT=\"quiet\nsplash\"\n").contains("doesn't end"));
        assert!(refused("GRUB_CMDLINE_LINUX_DEFAULT=\"quiet $EXTRA\"\n").contains("shell"));
        assert!(refused("GRUB_CMDLINE_LINUX_DEFAULT=\"quiet\" EXTRA=1\n").contains("goes on"));
        // single quotes take $ as it is
        added("GRUB_CMDLINE_LINUX_DEFAULT='a$b'\n");
        // the other line counts only when it has a word that is in the way
        for (other, word) in [
            ("GRUB_CMDLINE_LINUX=apparmor=0", "apparmor=0"),
            ("GRUB_CMDLINE_LINUX=\"$MINE apparmor=0\"", "apparmor=0"),
            ("GRUB_CMDLINE_LINUX=\"a\nlsm=yama\"", "lsm=yama"),
            ("GRUB_CMDLINE_LINUX=\"a\"\nGRUB_CMDLINE_LINUX+=\" lsm=yama\"", "lsm=yama"),
            ("GRUB_CMDLINE_LINUX_DEFAULT+=\" apparmor=0\"", "apparmor=0"),
        ] {
            let line = 1 + other.matches('\n').count();
            let why = refused(&format!("{other}\nGRUB_CMDLINE_LINUX_DEFAULT=\"quiet\"\n"));
            assert_eq!(why, format!("line {line} has {word}, but can't be read for certain: remove that by hand"), "{other}");
            added(&format!("{}\nGRUB_CMDLINE_LINUX_DEFAULT=\"quiet\"\n", other.replace(word, "b")));
        }
        added("#GRUB_CMDLINE_LINUX=\"apparmor=0\"\nGRUB_CMDLINE_LINUX_RECOVERY=\"single apparmor=0\"\nGRUB_CMDLINE_LINUX_DEFAULT=\"q\"\n");
    }

    /// LAB-101: the words that keep AppArmor off, as the kernel reads them, and nothing that only looks like one.
    #[test]
    fn the_words_in_the_way() {
        for word in [
            "apparmor=0",
            "apparmor=00",
            "apparmor=0x0",
            "apparmor.enabled=disabled",
            "apparmor.enabled=0",
            "apparmor.enabled=N",
            "apparmor.enabled=off",
            "lsm=yama",
            "lsm=",
        ] {
            assert!(in_the_way(word), "{word}");
            assert_eq!(take_out(format!("quiet  {word} rw").as_bytes()), (b"quiet rw".to_vec(), vec![word.to_string()]));
            assert_eq!(take_out(format!("{word} rw\n").as_bytes()).0, b"rw\n");
            assert_eq!(take_out(format!("rw {word}\n").as_bytes()).0, b"rw\n");
            assert_eq!(take_out(format!("{word}\n").as_bytes()).0, b"");
        }
        assert!(in_the_way("lsm=\"landlock,yama\"") && !in_the_way(&APPARMOR_WORD.replace("lsm=", "lsm=\"").replace("bpf", "bpf\"")));
        for word in [APPARMOR_WORD, "apparmor=1", "apparmor=", "apparmor.enabled=on", "lsm.debug", "security=yama", "xlsm=yama", "apparmor"]
        {
            assert!(!in_the_way(word), "{word}");
        }
        // what is left is no comment
        assert_eq!(take_out(b"apparmor=0  #quiet root=UUID=1").0, b" #quiet root=UUID=1");
        // a blank in quotes parts no words
        let line = b"dyndbg=\"file x lsm=yama +p\" quiet";
        assert_eq!(take_out(line), (line.to_vec(), vec![]));
        let (kept, took) = take_out(b"  lsm=yama a apparmor=0 lsm=bpf b ");
        assert_eq!((&kept[..], took.join(" ")), (&b"a b "[..], "lsm=yama apparmor=0 lsm=bpf".into()));
    }

    #[test]
    fn the_word_leaves_out_no_module_the_kernel_runs() {
        assert!(left_out(OFF).is_empty());
        assert!(left_out("capability,landlock,lockdown,yama,bpf,ima,evm\n").is_empty());
        assert_eq!(left_out("capability,lockdown,yama,selinux,bpf"), ["selinux"]);
    }

    /// A system for the fix: /sys with AppArmor built in but off, the apparmor package and its service's link, /etc/default/grub
    /// (`grub`), /proc/cmdline, and a stand-in grub-mkconfig (`mkconfig`'s body) that records its arguments.
    fn system(grub: &str, mkconfig: &str) -> (TempDir, String) {
        let d = TempDir::new();
        for dir in ["sys/module/apparmor/parameters", "sys/kernel/security", "usr/bin", "etc/default", "boot/grub", "proc", "bin"] {
            std::fs::create_dir_all(d.p(dir)).unwrap();
        }
        std::fs::write(d.p("sys/module/apparmor/parameters/enabled"), "N\n").unwrap();
        std::fs::write(d.p("sys/kernel/security/lsm"), OFF).unwrap();
        std::fs::write(d.p("usr/bin/apparmor_parser"), "").unwrap();
        std::fs::create_dir_all(d.p("etc/systemd/system/multi-user.target.wants")).unwrap();
        std::os::unix::fs::symlink(
            "/usr/lib/systemd/system/apparmor.service",
            d.p("etc/systemd/system/multi-user.target.wants/apparmor.service"),
        )
        .unwrap();
        std::fs::write(d.p("etc/default/grub"), grub).unwrap();
        std::fs::write(d.p("proc/cmdline"), "BOOT_IMAGE=/vmlinuz-linux-cachyos quiet\n").unwrap();
        std::fs::write(d.p("boot/grub/grub.cfg"), "the installer's menu\n").unwrap();
        let mk = d.p("bin/grub-mkconfig");
        crate::testutil::script(&mk, &format!("echo \"$@\" >> '{}'\n{mkconfig}", d.p("mkconfig-ran")));
        (d, mk)
    }

    /// The made-up system's folder, as the fix takes it (no / at the end).
    fn root(d: &TempDir) -> String {
        d.0.to_string_lossy().into_owned()
    }

    const MENU: &str = "printf 'menuentry \"Labyrinth OS\" {\\n}\\n' > \"$2\"";

    /// The stand-in grub-mkconfig at MK as the fix's programs: on GRUB nothing else runs.
    fn grub_mkconfig(mk: &str) -> impl FnMut(&[&str]) -> i32 + '_ {
        move |argv: &[&str]| {
            assert_eq!(argv[0], "grub-mkconfig", "{argv:?}");
            sh::status(&[&[mk], &argv[1..]].concat())
        }
    }
    const GRUB: &str = "GRUB_DEFAULT=0\nGRUB_CMDLINE_LINUX_DEFAULT=\"quiet splash\"\nGRUB_CMDLINE_LINUX=\"\"\n";

    #[test]
    fn the_fix_adds_the_word_writes_the_menu_and_says_to_restart() {
        let (d, mk) = system(GRUB, MENU);
        let done = fix(&root(&d), &mut grub_mkconfig(&mk), &mut unasked).unwrap();
        assert!(done.starts_with(&format!("added {APPARMOR_WORD} to GRUB_CMDLINE_LINUX_DEFAULT in {}", d.p("etc/default/grub"))), "{done}");
        assert!(done.ends_with("Restart to turn AppArmor on."), "{done}");
        assert_eq!(
            std::fs::read_to_string(d.p("etc/default/grub")).unwrap(),
            GRUB.replace("splash\"", &format!("splash {APPARMOR_WORD}\""))
        );
        assert_eq!(std::fs::read_to_string(d.p("boot/grub/grub.cfg")).unwrap(), "menuentry \"Labyrinth OS\" {\n}\n");
        assert_eq!(std::fs::read_to_string(d.p("mkconfig-ran")).unwrap(), format!("-o {}\n", d.p("boot/grub/grub.cfg.new")));
        assert!(!sh::exists(&d.p("boot/grub/grub.cfg.new")) && !sh::exists(&d.p("etc/default/grub.labyrinth-new")));
        // run again before the restart: the word is there, the menu is written again, the file stays as it is
        let again = fix(&root(&d), &mut grub_mkconfig(&mk), &mut unasked).unwrap();
        assert!(again.contains("already has lsm=landlock,lockdown,yama,integrity,apparmor,bpf; wrote"), "{again}");
        assert_eq!(std::fs::read_to_string(d.p("etc/default/grub")).unwrap().matches(APPARMOR_WORD).count(), 1);
    }

    #[test]
    fn the_fix_keeps_the_grub_file_when_grub_mkconfig_fails() {
        // grub-mkconfig fails; then one that writes a menu without entries
        // (the first has written beside that file already, as grub-mkconfig itself does)
        for body in ["printf x > \"$2\".new; exit 1", "printf '' > \"$2\""] {
            let (d, mk) = system(GRUB, body);
            let why = fix(&root(&d), &mut grub_mkconfig(&mk), &mut unasked).unwrap_err();
            assert!(why.ends_with(&format!("{} is as it was", d.p("etc/default/grub"))), "{why}");
            assert_eq!(std::fs::read_to_string(d.p("etc/default/grub")).unwrap(), GRUB);
            assert_eq!(std::fs::read_to_string(d.p("boot/grub/grub.cfg")).unwrap(), "the installer's menu\n");
            assert_eq!(std::fs::read_dir(d.p("boot/grub")).unwrap().count(), 1, "nothing is left beside the menu");
        }
    }

    /// A rollback has put another system in the place of this one (GRUB has no note of it), and an older version runs: the menu is theirs.
    #[test]
    fn the_fix_changes_nothing_while_another_system_starts_next() {
        let on = |line: &str, mounted: &str| {
            let (d, mk) = system(GRUB, MENU);
            std::fs::create_dir_all(d.p("proc/self")).unwrap();
            std::fs::write(d.p("proc/cmdline"), format!("BOOT_IMAGE=/vmlinuz-linux-cachyos root=UUID=1 {line} quiet\n")).unwrap();
            std::fs::write(d.p("proc/self/mountinfo"), format!("30 1 0:26 {mounted} / rw - btrfs /dev/sda2 rw\n")).unwrap();
            let done = fix(&root(&d), &mut grub_mkconfig(&mk), &mut unasked);
            let same = std::fs::read_to_string(d.p("etc/default/grub")).unwrap() == GRUB && !sh::exists(&d.p("mkconfig-ran"));
            assert_eq!(done.is_err(), same, "{done:?}");
            done
        };
        let why = on("rootflags=subvol=@", "/@broken-2026-12-31-200000").unwrap_err();
        assert!(why.starts_with("restart first: a rollback has replaced this system") && why.ends_with("; nothing changed"), "{why}");
        let why = on("rootflags=subvol=@/.snapshots/7/snapshot", "/@/.snapshots/7/snapshot").unwrap_err();
        assert!(why.starts_with("you're using a restore point"), "{why}");
        on("rootflags=subvol=@", "/@").unwrap();
    }

    #[test]
    fn the_fix_refuses_and_changes_nothing() {
        let unchanged = |d: &TempDir, grub: &str| {
            assert_eq!(std::fs::read_to_string(d.p("etc/default/grub")).unwrap(), grub);
            assert!(!sh::exists(&d.p("mkconfig-ran")), "grub-mkconfig did not run");
        };
        // the kernel runs a module the word would leave out
        let (d, mk) = system(GRUB, MENU);
        std::fs::write(d.p("sys/kernel/security/lsm"), "capability,landlock,lockdown,yama,selinux,bpf").unwrap();
        assert!(fix(&root(&d), &mut grub_mkconfig(&mk), &mut unasked).unwrap_err().starts_with("the kernel also runs selinux"));
        unchanged(&d, GRUB);
        // no apparmor package
        let (d, mk) = system(GRUB, MENU);
        std::fs::remove_file(d.p("usr/bin/apparmor_parser")).unwrap();
        assert!(fix(&root(&d), &mut grub_mkconfig(&mk), &mut unasked).unwrap_err().contains("sudo pacman -S --needed apparmor"));
        unchanged(&d, GRUB);
        // the word on this start's kernel line already, and AppArmor still off: writing the menu again would not help
        let (d, mk) = system(&GRUB.replace("splash\"", &format!("splash {APPARMOR_WORD}\"")), MENU);
        std::fs::write(d.p("proc/cmdline"), format!("BOOT_IMAGE=/vmlinuz quiet {APPARMOR_WORD}\n")).unwrap();
        assert!(fix(&root(&d), &mut grub_mkconfig(&mk), &mut unasked).unwrap_err().contains("journalctl -k -g apparmor"));
        // on already, or not in this kernel at all
        let (d, mk) = system(GRUB, MENU);
        std::fs::write(d.p("sys/module/apparmor/parameters/enabled"), "Y\n").unwrap();
        std::fs::write(d.p("sys/kernel/security/lsm"), ON).unwrap();
        assert_eq!(fix(&root(&d), &mut grub_mkconfig(&mk), &mut unasked).unwrap(), "AppArmor is already on; nothing changed");
        unchanged(&d, GRUB);
        std::fs::remove_dir_all(d.p("sys/module/apparmor")).unwrap();
        assert!(fix(&root(&d), &mut grub_mkconfig(&mk), &mut unasked).unwrap_err().starts_with("this kernel has no AppArmor"));
        unchanged(&d, GRUB);
        // GRUB's menu is not at the usual place; no /etc/default/grub
        let (d, mk) = system(GRUB, MENU);
        std::fs::remove_file(d.p("boot/grub/grub.cfg")).unwrap();
        assert!(fix(&root(&d), &mut grub_mkconfig(&mk), &mut unasked).unwrap_err().contains(
            "doesn't have GRUB's boot menu in the usual \
                                                                                             place"
        ));
        unchanged(&d, GRUB);
        let (d, mk) = system(GRUB, MENU);
        std::fs::remove_file(d.p("etc/default/grub")).unwrap();
        assert!(fix(&root(&d), &mut grub_mkconfig(&mk), &mut unasked)
            .unwrap_err()
            .starts_with(&format!("couldn't read {}", d.p("etc/default/grub"))));
        assert!(!sh::exists(&d.p("mkconfig-ran")));
    }

    /// LAB-101: /etc/default/grub with a word in the way, what the file is after a yes, and the words that went, each with its line.
    #[test]
    fn the_fix_on_grub_takes_the_words_in_the_way_out_after_a_yes() {
        let grub = |linux: &str, default: &str| {
            format!("GRUB_CMDLINE_LINUX_DEFAULT=\"{default}\"\nGRUB_CMDLINE_LINUX=\"{linux}\" # mine\nGRUB_TIMEOUT=5\n")
        };
        let quiet: &str = &format!("quiet {APPARMOR_WORD}");
        let cases = [
            (("audit=0 apparmor=0", "quiet"), ("audit=0", quiet), "apparmor=0 out of GRUB_CMDLINE_LINUX"),
            (("lsm=landlock,yama audit=0", "quiet"), ("audit=0", quiet), "lsm=landlock,yama out of GRUB_CMDLINE_LINUX"),
            (("", "apparmor=0 quiet"), ("", quiet), "apparmor=0 out of GRUB_CMDLINE_LINUX_DEFAULT"),
            (("", "lsm=landlock,yama quiet"), ("", quiet), "lsm=landlock,yama out of GRUB_CMDLINE_LINUX_DEFAULT"),
            (
                ("lsm=yama", "quiet apparmor=0"),
                ("", quiet),
                "apparmor=0 out of GRUB_CMDLINE_LINUX_DEFAULT and lsm=yama out of GRUB_CMDLINE_LINUX",
            ),
            // the word is there already, and something else has the last say
            ((APPARMOR_WORD, "quiet lsm=yama"), (APPARMOR_WORD, "quiet"), "lsm=yama out of GRUB_CMDLINE_LINUX_DEFAULT"),
            (("apparmor=0", quiet), ("", quiet), "apparmor=0 out of GRUB_CMDLINE_LINUX"),
        ];
        for (was, want, took) in cases {
            let (was, want) = (grub(was.0, was.1), grub(want.0, want.1));
            // no: nothing is changed, and it says which words
            let (d, mk) = system(&was, MENU);
            let mut asked = vec![];
            let mut answer = |yes: bool| {
                fix(&root(&d), &mut grub_mkconfig(&mk), &mut |q: &str| {
                    asked.push(q.to_string());
                    yes
                })
            };
            assert_eq!(
                answer(false).unwrap_err(),
                format!(
                    "AppArmor can't be turned on without taking {took}, and that needs a yes in a \
                                                            terminal; nothing changed"
                )
            );
            assert_eq!(std::fs::read_to_string(d.p("etc/default/grub")).unwrap(), was);
            assert!(!sh::exists(&d.p("mkconfig-ran")), "grub-mkconfig did not run");
            // yes
            let done = answer(true).unwrap();
            assert!(done.starts_with(&format!("took {took}; ")) && done.ends_with("Restart to turn AppArmor on."), "{done}");
            assert_eq!(std::fs::read_to_string(d.p("etc/default/grub")).unwrap(), want);
            assert_eq!(std::fs::read_to_string(d.p("boot/grub/grub.cfg")).unwrap(), "menuentry \"Labyrinth OS\" {\n}\n");
            assert_eq!(asked.len(), 2);
            for t in took.split(" and ") {
                assert!(asked[0].contains(&format!("\n  {}\n", t.replace(" out of ", " in "))), "{}", asked[0]);
            }
            // and the next run has nothing to ask
            fix(&root(&d), &mut grub_mkconfig(&mk), &mut unasked).unwrap();
        }
        // grub-mkconfig fails after the yes: the words are back
        let was = grub("apparmor=0", "quiet");
        let (d, mk) = system(&was, "exit 1");
        assert!(fix(&root(&d), &mut grub_mkconfig(&mk), &mut |_: &str| true).unwrap_err().ends_with("is as it was"));
        assert_eq!(std::fs::read_to_string(d.p("etc/default/grub")).unwrap(), was);
        // a list with a module that the word would leave out is no question
        let was = grub("lsm=landlock,selinux,bpf", "quiet");
        let (d, mk) = system(&was, MENU);
        let why = fix(&root(&d), &mut grub_mkconfig(&mk), &mut unasked).unwrap_err();
        assert!(why.starts_with("lsm=landlock,selinux,bpf in GRUB_CMDLINE_LINUX also names selinux"), "{why}");
        assert!(why.ends_with(": the kernel runs either selinux or AppArmor, never both; nothing changed"), "{why}");
        assert_eq!(std::fs::read_to_string(d.p("etc/default/grub")).unwrap(), was);
    }

    #[test]
    fn the_fix_says_when_the_service_is_not_enabled() {
        let (d, mk) = system(GRUB, MENU);
        std::fs::remove_file(d.p("etc/systemd/system/multi-user.target.wants/apparmor.service")).unwrap();
        assert!(fix(&root(&d), &mut grub_mkconfig(&mk), &mut unasked)
            .unwrap()
            .ends_with("\napparmor.service isn't turned on, so no profiles would load: sudo systemctl enable apparmor.service"));
    }

    const KERNELS: [(&str, &str); 2] = [("linux-cachyos", "6.18.1-2-cachyos"), ("linux-cachyos-lts", "6.12.9-1-cachyos-lts")];

    /// A system on systemd-boot for the fix: /sys with AppArmor built in but off, the apparmor package and its service's link
    /// (`system`'s, without GRUB's files), the installer's /etc/kernel/cmdline (LINE), and two kernels with their UKI presets
    /// and UKIs built from it.
    fn sd_system(line: &str) -> TempDir {
        let (d, _) = system(GRUB, MENU);
        std::fs::remove_dir_all(d.p("boot/grub")).unwrap();
        std::fs::remove_file(d.p("etc/default/grub")).unwrap();
        let r = root(&d);
        boot::test_system(&r, "labyrinth", &KERNELS);
        std::fs::create_dir_all(d.p("etc/kernel")).unwrap();
        std::fs::write(d.p("etc/kernel/cmdline"), line).unwrap();
        for (base, version) in KERNELS {
            boot::uki_preset(&r, base, version).unwrap();
        }
        boot::test_build(&r);
        d
    }

    /// mkinitcpio as the fix's programs: each call recorded in RAN; with exit code 0 it builds the UKIs at ROOT, unless STALE.
    fn mkinitcpio<'a>(root: &'a str, code: i32, stale: bool, ran: &'a mut Vec<String>) -> impl FnMut(&[&str]) -> i32 + 'a {
        move |argv: &[&str]| {
            ran.push(argv.join(" "));
            assert_eq!(argv, ["mkinitcpio", "-P"], "only mkinitcpio runs on systemd-boot");
            if code == 0 && !stale {
                boot::test_build(root);
            }
            code
        }
    }

    const SD_LINE: &str = "quiet splash root=UUID=1 rootflags=subvol=@ rw\n";

    /// On systemd-boot the word goes into its own drop-in, never into the installer's /etc/kernel/cmdline, and every UKI is
    /// built again with it; a second run before the restart builds them again and adds nothing.
    #[test]
    fn the_fix_on_systemd_boot_writes_a_drop_in_and_builds_the_images() {
        let d = sd_system(SD_LINE);
        let r = root(&d);
        let mut ran = vec![];
        let done = fix(&r, &mut mkinitcpio(&r, 0, false, &mut ran), &mut unasked).unwrap();
        assert_eq!(
            done,
            format!(
                "added {APPARMOR_WORD} to the kernel's command line in /etc/cmdline.d/labyrinth-apparmor.conf and rebuilt the startup \
                 images (mkinitcpio -P). Restart to turn AppArmor on."
            )
        );
        assert_eq!(ran, ["mkinitcpio -P"]);
        assert_eq!(
            std::fs::read_to_string(d.p("etc/cmdline.d/labyrinth-apparmor.conf")).unwrap(),
            format!("# labyrinth-selfcheck --fix-apparmor: the kernel's security modules, AppArmor among them\n{APPARMOR_WORD}\n")
        );
        assert_eq!(std::fs::read_to_string(d.p("etc/kernel/cmdline")).unwrap(), SD_LINE, "the installer's file is never written");
        for (base, _) in KERNELS {
            assert_eq!(
                boot::uki_cmdline(&d.p(&format!("boot/EFI/Linux/labyrinth-{base}.efi"))).unwrap(),
                format!("quiet splash root=UUID=1 rootflags=subvol=@ rw {APPARMOR_WORD} ")
            );
        }
        assert!(!sh::exists(&d.p("etc/default/grub")) && !sh::exists(&d.p("boot/grub")), "nothing of GRUB's");
        let again = fix(&r, &mut mkinitcpio(&r, 0, false, &mut ran), &mut unasked).unwrap();
        assert!(again.starts_with(&format!("the kernel's command line already has {APPARMOR_WORD}; rebuilt the startup images")));
        assert_eq!(ran.len(), 2);
        assert_eq!(std::fs::read_to_string(d.p("etc/cmdline.d/labyrinth-apparmor.conf")).unwrap().matches(APPARMOR_WORD).count(), 1);
        // the service's link missing: said, as on GRUB
        std::fs::remove_file(d.p("etc/systemd/system/multi-user.target.wants/apparmor.service")).unwrap();
        assert!(fix(&r, &mut mkinitcpio(&r, 0, false, &mut ran), &mut unasked)
            .unwrap()
            .ends_with("sudo systemctl enable apparmor.service"));
    }

    #[test]
    fn the_fix_on_systemd_boot_refuses_and_changes_nothing() {
        // the word on this start's line already (the installer's own options), and AppArmor still off
        let d = sd_system(&format!("quiet {APPARMOR_WORD} rw\n"));
        let r = root(&d);
        std::fs::write(d.p("proc/cmdline"), format!("quiet {APPARMOR_WORD} rw\n")).unwrap();
        let mut ran = vec![];
        assert!(fix(&r, &mut mkinitcpio(&r, 0, false, &mut ran), &mut unasked).unwrap_err().contains("journalctl -k -g apparmor"));
        assert!(ran.is_empty());
        // a rollback waits for the restart: what is on /boot is the next system's
        let d = sd_system(SD_LINE);
        let r = root(&d);
        std::fs::create_dir_all(d.p("run")).unwrap();
        std::fs::write(d.p("run/labyrinth-rollback-pending"), "the rollback to snapshot 7\n").unwrap();
        let why = "restart first: the rollback to snapshot 7 is waiting for a restart, and startup images built now would replace the \
                   next system's; nothing changed";
        assert_eq!(fix(&r, &mut mkinitcpio(&r, 0, false, &mut ran), &mut unasked).unwrap_err(), why);
        assert!(ran.is_empty() && !sh::exists(&d.p("etc/cmdline.d")));
    }

    /// grub-mkconfig reads /etc/default/grub.d after the file that the fix writes: the menu itself has to have the word.
    #[test]
    fn a_menu_without_the_word_is_not_put_in_place() {
        let entry = |line: &str| format!("printf 'menuentry \"x\" {{\\n\\tlinux\\t/vmlinuz {line}\\n}}\\n' > \"$2\"");
        for (line, good) in [
            (format!("apparmor=0 quiet {APPARMOR_WORD}"), false),
            ("quiet".into(), false),
            (format!("quiet {APPARMOR_WORD}"), true),
            // one entry that has it will do: others can be somebody's own
            (format!("quiet\\n\\tlinux /vmlinuz {APPARMOR_WORD}"), true),
        ] {
            let (d, mk) = system(GRUB, &entry(&line));
            let r = fix(&root(&d), &mut grub_mkconfig(&mk), &mut unasked);
            assert_eq!(r.is_ok(), good, "{line}: {r:?}");
            if let Err(why) = r {
                assert!(why.contains("/etc/default/grub.d") && why.ends_with("is as it was"), "{why}");
                assert_eq!(std::fs::read_to_string(d.p("etc/default/grub")).unwrap(), GRUB);
                assert_eq!(std::fs::read_to_string(d.p("boot/grub/grub.cfg")).unwrap(), "the installer's menu\n");
            }
        }
    }

    /// The installer puts the word on the line; with apparmor=0 beside it AppArmor is off, and a run after that is taken out (by the
    /// fix or by hand) and before the restart builds again.
    #[test]
    fn the_fix_goes_on_when_this_start_had_a_word_in_the_way() {
        let started = format!("quiet {APPARMOR_WORD} rw apparmor=0\n");
        let d = sd_system(&started);
        let (r, mut ran) = (root(&d), vec![]);
        std::fs::write(d.p("proc/cmdline"), &started).unwrap();
        fix(&r, &mut mkinitcpio(&r, 1, false, &mut ran), &mut |_: &str| true).unwrap_err();
        let done = fix(&r, &mut mkinitcpio(&r, 0, false, &mut ran), &mut unasked).unwrap();
        assert!(done.contains("rebuilt the startup images") && ran.len() == 2, "{done}");
        let (d, mk) = system(&GRUB.replace("splash\"", &format!("splash {APPARMOR_WORD}\"")), MENU);
        std::fs::write(d.p("proc/cmdline"), &started).unwrap();
        fix(&root(&d), &mut grub_mkconfig(&mk), &mut unasked).unwrap();
    }

    /// LAB-101: the same on systemd-boot, where the words can be in the installer's file and in any drop-in.
    #[test]
    fn the_fix_on_systemd_boot_takes_the_words_in_the_way_out_after_a_yes() {
        let ours = format!("# labyrinth-selfcheck --fix-apparmor: the kernel's security modules, AppArmor among them\n{APPARMOR_WORD}\n");
        let more = format!("# mine\naudit=1\n{APPARMOR_WORD}\n");
        let has = |d: &TempDir, name: &str| std::fs::read_to_string(d.p(name)).ok();
        let (line_file, mine, own) = ("etc/kernel/cmdline", "etc/cmdline.d/mine.conf", "etc/cmdline.d/labyrinth-apparmor.conf");
        // (/etc/kernel/cmdline, mine.conf, the fix's drop-in) before and after a yes, and the words that went
        type Files<'a> = (&'a str, Option<&'a str>, Option<&'a str>);
        let cases: [(Files, Files, &str); 6] = [
            (("quiet apparmor=0 rw\n", None, None), ("quiet rw\n", None, Some(&ours)), "apparmor=0 out of /etc/kernel/cmdline"),
            (("lsm=landlock,yama rw\n", None, None), ("rw\n", None, Some(&ours)), "lsm=landlock,yama out of /etc/kernel/cmdline"),
            (
                ("quiet rw\n", Some("# lsm=yama was here\napparmor=0\naudit=0\n"), None),
                ("quiet rw\n", Some("# lsm=yama was here\naudit=0\n"), Some(&ours)),
                "apparmor=0 out of /etc/cmdline.d/mine.conf",
            ),
            // a drop-in read after the fix's own had the last say
            (
                ("quiet rw\n", Some("lsm=yama\n"), Some(&ours)),
                ("quiet rw\n", Some(""), Some(&ours)),
                "lsm=yama out of /etc/cmdline.d/mine.conf",
            ),
            (
                ("quiet apparmor=0 rw\n", None, Some("lsm=yama\n")),
                ("quiet rw\n", None, Some(&ours)),
                "apparmor=0 out of /etc/kernel/cmdline and lsm=yama out of /etc/cmdline.d/labyrinth-apparmor.conf",
            ),
            // what somebody added to the fix's own file stays
            (
                ("quiet rw\n", None, Some("# mine\nlsm=yama audit=1\n")),
                ("quiet rw\n", None, Some(&more)),
                "lsm=yama out of /etc/cmdline.d/labyrinth-apparmor.conf",
            ),
        ];
        for (was, want, took) in cases {
            let system = || {
                let d = sd_system(was.0);
                std::fs::create_dir_all(d.p("etc/cmdline.d")).unwrap();
                for (name, text) in [(mine, was.1), (own, was.2)] {
                    text.into_iter().for_each(|t| std::fs::write(d.p(name), t).unwrap());
                }
                d
            };
            let files = |d: &TempDir| (has(d, line_file).unwrap(), has(d, mine), has(d, own));
            let texts = |f: Files| (f.0.to_string(), f.1.map(String::from), f.2.map(String::from));
            let (d, mut ran) = (system(), vec![]);
            let r = root(&d);
            let why = fix(&r, &mut mkinitcpio(&r, 0, false, &mut ran), &mut |_: &str| false).unwrap_err();
            assert_eq!(
                why,
                format!("AppArmor can't be turned on without taking {took}, and that needs a yes in a terminal; nothing changed")
            );
            assert!(ran.is_empty() && files(&d) == texts(was));
            let done = fix(&r, &mut mkinitcpio(&r, 0, false, &mut ran), &mut |_: &str| true).unwrap();
            assert!(done.starts_with(&format!("took {took}; ")), "{done}");
            assert_eq!((files(&d), ran.len()), (texts(want), 1));
            let built = boot::uki_cmdline(&d.p("boot/EFI/Linux/labyrinth-linux-cachyos.efi")).unwrap();
            assert!(built.contains(APPARMOR_WORD) && !built.contains("apparmor=0") && !built.contains("lsm=yama"), "{built}");
            fix(&r, &mut mkinitcpio(&r, 0, false, &mut ran), &mut unasked).unwrap();
            // a build that fails keeps the files, and says what went
            let d = system();
            let r = root(&d);
            let why = fix(&r, &mut mkinitcpio(&r, 1, false, &mut ran), &mut |_: &str| true).unwrap_err();
            assert!(why.contains(&format!("might not have the word; {took} now")), "{why}");
            assert_eq!(files(&d), texts(want));
        }
        // a file that cannot be written: the one before it is put back
        let d = sd_system("quiet apparmor=0 rw\n");
        let (r, mut ran) = (root(&d), vec![]);
        std::fs::create_dir_all(d.p("etc/cmdline.d/labyrinth-apparmor.conf")).unwrap();
        let why = fix(&r, &mut mkinitcpio(&r, 0, false, &mut ran), &mut |_: &str| true).unwrap_err();
        assert!(why.starts_with("couldn't write /etc/cmdline.d/labyrinth-apparmor.conf") && why.ends_with("nothing changed"), "{why}");
        assert!(ran.is_empty() && has(&d, line_file).as_deref() == Some("quiet apparmor=0 rw\n"));
        // a list with a module that the word would leave out is no question
        let d = sd_system("quiet lsm=yama,smack rw\n");
        let r = root(&d);
        let why = fix(&r, &mut mkinitcpio(&r, 0, false, &mut ran), &mut unasked).unwrap_err();
        assert!(why.starts_with("lsm=yama,smack in /etc/kernel/cmdline also names smack") && ran.is_empty(), "{why}");
    }

    /// A build that fails, or exits 0 and leaves the UKIs as they were: an error that says what is left to do; the drop-in
    /// stays, so the next build that succeeds puts the word in.
    #[test]
    fn the_fix_on_systemd_boot_when_the_build_fails() {
        let d = sd_system(SD_LINE);
        let r = root(&d);
        let mut ran = vec![];
        let err = fix(&r, &mut mkinitcpio(&r, 1, false, &mut ran), &mut unasked).unwrap_err();
        assert_eq!(
            err,
            format!(
                "mkinitcpio -P failed (exit code 1), so the startup images might not have the word; \
                 /etc/cmdline.d/labyrinth-apparmor.conf has {APPARMOR_WORD} now. Fix what it reported, then run sudo mkinitcpio -P and \
                 restart"
            )
        );
        assert!(sh::exists(&d.p("etc/cmdline.d/labyrinth-apparmor.conf")));
        // the images are made, and one of somebody's own preset is not signed: it would not be after another run either
        let made_all_the_same = |argv: &[&str]| {
            boot::test_build(&r);
            i32::from(argv == ["mkinitcpio", "-P"])
        };
        let err = fix(&r, &mut { made_all_the_same }, &mut unasked).unwrap_err();
        assert_eq!(
            err,
            "mkinitcpio -P ended with an error (exit code 1), but every startup image has the word. Fix what it reported and run sudo \
             mkinitcpio -P again. If it only says that an image isn't signed, sign the image as it says instead. Then restart"
        );
        // there is no image that could carry it
        for file in std::fs::read_dir(d.p("boot/EFI/Linux")).unwrap() {
            std::fs::remove_file(file.unwrap().path()).unwrap();
        }
        let err = fix(&r, &mut |_: &[&str]| 1, &mut unasked).unwrap_err();
        assert!(err.starts_with("mkinitcpio -P failed (exit code 1), so the startup images might not have the word. "), "{err}");
        // nor a preset that one would be made by
        std::fs::remove_dir_all(d.p("etc/mkinitcpio.d")).unwrap();
        assert_eq!(boot::ukis_carry_cmdline(&r), Ok(0));
        assert_eq!(fix(&r, &mut |_: &[&str]| 1, &mut unasked).unwrap_err(), err);
        let d = sd_system(SD_LINE);
        let r = root(&d);
        std::fs::create_dir_all(d.p("etc/cmdline.d")).unwrap();
        std::fs::write(d.p("etc/cmdline.d/labyrinth-apparmor.conf"), format!("{APPARMOR_WORD}\n")).unwrap();
        let err = fix(&r, &mut mkinitcpio(&r, 0, true, &mut ran), &mut unasked).unwrap_err();
        assert_eq!(
            err,
            "after mkinitcpio -P, /boot/EFI/Linux/labyrinth-linux-cachyos.efi wasn't built with the system's command line: it has 'quiet \
             splash root=UUID=1 rootflags=subvol=@ rw'"
        );
        assert_eq!(ran, ["mkinitcpio -P", "mkinitcpio -P"]);
        assert!(fix(&r, &mut mkinitcpio(&r, 0, false, &mut ran), &mut unasked)
            .unwrap()
            .contains(&format!("already has {APPARMOR_WORD}; rebuilt the startup images")));
    }
}
