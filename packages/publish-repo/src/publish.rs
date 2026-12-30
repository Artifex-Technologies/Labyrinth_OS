//! The publish itself, in the script's order:
//!
//!   1. fresh copies of Labyrinth_OS, Yggdrasil, Sarina, Heimdall and Limbo from GitHub (main as pushed, never a working tree
//!      with unfinished changes), side by side in the work folder;
//!   2. the packages built from them (src/build.rs): Labyrinth's and Yggdrasil's recipes and the store's own
//!      (profile/airootfs/usr/share/labyrinth/pkgbuilds), only those whose sources changed since their last good build, a
//!      few at a time; a build that fails is named with its cause and the others go on (that package's last good build
//!      stays published); each recipe works out its version and build number (docs/VERSIONING.md);
//!   3. nothing more when no source changed since the last publish and nothing was built (unless --force);
//!   4. of each package the newest build; a build whose files and dependencies are the same as what is already published, at
//!      the same version, is not published again (the published one stays, so nobody downloads the same program twice); a
//!      release (a new version) is always published; a package that needs one of ours which is neither built nor published
//!      is held back (pacman would refuse the whole update on every installed system), its last published build stays;
//!   5. each package and the database signed with Labyrinth's key (its own keyring, ~/.local/share/labyrinth-signing/gnupg;
//!      the backup and how to restore it are on Proton Drive, Documents/Github/Labyrinth_OS/package-signing-key);
//!   6. uploaded: the packages first, the database last; that is written down, then the files of the publish before last are
//!      removed (the last publish's stay a day, for systems that read the database just before this one replaced it).
//!
//! Left out on purpose: software whose licence does not allow passing it on (Proton Pass, VS Code: Agora installs those
//! from the AUR, downloaded from Proton and Microsoft). See docs/PACKAGE_REPO.md.

use crate::build::Failure;
use crate::bulletins;
use crate::cmd::{Cmd, R};
use crate::pkg;
use crate::py::{pathlib, state_json, strip};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const ORG: &str = "Artifex-Technologies";
pub const GH_REPO: &str = "Artifex-Technologies/Labyrinth_OS";
pub const TAG: &str = "packages";
pub const REPO_NAME: &str = "labyrinth";
pub const KEY: &str = "C9CE784C8BD9B661042075972D3BD4B1E7CD07A5";
pub const SOURCES: [&str; 5] = ["Labyrinth_OS", "Yggdrasil", "Sarina", "Heimdall", "Limbo"];

pub fn say(msg: &str) {
    // one line at a time into the journal, as it happens
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "==> {msg}");
    let _ = out.flush();
}

/// Where everything happens. Outside the home folder: each package's .BUILDINFO names the folder it was built in, and a path
/// under /home names the account (the folder is made once, owned by the account that publishes: docs/PACKAGE_REPO.md).
pub fn work_dir() -> PathBuf {
    match std::env::var_os("LABYRINTH_PUBLISH_DIR") {
        Some(v) => pathlib(&v),
        None => PathBuf::from("/var/lib/labyrinth-publish"),
    }
}

/// The signing keyring: Labyrinth's own, never the account's GnuPG.
pub fn gnupg_home() -> OsString {
    if let Some(v) = std::env::var_os("LABYRINTH_GNUPGHOME") {
        return v;
    }
    let home = match std::env::var_os("HOME") {
        Some(h) => {
            let b = h.as_bytes();
            let end = b.iter().rposition(|&c| c != b'/').map_or(0, |i| i + 1);
            if end == 0 {
                OsString::from("/")
            } else {
                OsStr::from_bytes(&b[..end]).to_os_string()
            }
        }
        #[allow(deprecated)] // fixed since Rust 1.85: the passwd entry when HOME is not set
        None => std::env::home_dir().map(PathBuf::into_os_string).unwrap_or_default(),
    };
    pathlib(&home).join(".local").join("share").join("labyrinth-signing").join("gnupg").into_os_string()
}

pub struct Options {
    pub force: bool,
    pub dry_run: bool,
}

struct Ctx {
    work: PathBuf,
    gnupg: OsString,
}

impl Ctx {
    fn gpg<I: IntoIterator<Item = S>, S: AsRef<OsStr>>(&self, args: I) -> Cmd {
        Cmd::new(["gpg"]).args(args).env("GNUPGHOME", &self.gnupg)
    }
}

fn shown(p: &Path) -> String {
    p.display().to_string()
}

fn io(what: &str, p: &Path, e: std::io::Error) -> String {
    format!("error: {what} {}: {e}", shown(p))
}

/// mkdir -p, but an empty path is "." (already there)
fn mkdir_p(p: &Path) -> R<()> {
    if p.as_os_str().is_empty() {
        return Ok(());
    }
    fs::create_dir_all(p).map_err(|e| io("cannot make the folder", p, e))
}

/// One publish at a time: two in the same work folder build in the same places and break each other's builds. The lock is
/// the kernel's, on a file in the work folder, so it is let go when the process ends, however it ends.
fn hold_lock(work: &Path) -> R<fs::File> {
    let p = work.join("publish.lock");
    let f = fs::OpenOptions::new().create(true).truncate(false).write(true).open(&p).map_err(|e| io("cannot open", &p, e))?;
    match f.try_lock() {
        Ok(()) => Ok(f),
        Err(fs::TryLockError::WouldBlock) => Err(format!("error: another publish is running in {} (it holds {})", shown(work), shown(&p))),
        Err(fs::TryLockError::Error(e)) => Err(io("cannot lock", &p, e)),
    }
}

/// Path.mkdir(parents=True): the folder must not be there yet
fn mkdir_new(p: &Path) -> R<()> {
    if let Some(parent) = p.parent() {
        mkdir_p(parent)?;
    }
    fs::create_dir(p).map_err(|e| io("cannot make the folder", p, e))
}

/// shutil.rmtree: a folder and everything in it; a link is refused, as rmtree refuses one
fn rmtree(p: &Path) -> R<()> {
    if p.symlink_metadata().map(|m| m.file_type().is_symlink()).unwrap_or(false) {
        return Err(format!("error: {} is a link, not a folder: not removed", shown(p)));
    }
    fs::remove_dir_all(p).map_err(|e| io("cannot remove", p, e))
}

/// shutil.copy2: contents, permission bits and times
pub(crate) fn copy2(from: &Path, to: &Path) -> R<()> {
    fs::copy(from, to).map_err(|e| format!("error: cannot copy {} to {}: {e}", shown(from), shown(to)))?;
    copy_times(from, to)
}

fn copy_times(from: &Path, to: &Path) -> R<()> {
    let m = fs::metadata(from).map_err(|e| io("cannot read", from, e))?;
    let mut times = fs::FileTimes::new();
    if let Ok(t) = m.accessed() {
        times = times.set_accessed(t);
    }
    if let Ok(t) = m.modified() {
        times = times.set_modified(t);
    }
    let f = fs::File::options()
        .read(m.is_dir())
        .write(!m.is_dir())
        .open(to)
        .or_else(|_| fs::File::open(to))
        .map_err(|e| io("cannot open", to, e))?;
    f.set_times(times).map_err(|e| io("cannot set the times of", to, e))
}

/// shutil.copytree (links followed): the folder must not be there yet
fn copytree(from: &Path, to: &Path) -> R<()> {
    mkdir_new(to)?;
    for e in fs::read_dir(from).map_err(|e| io("cannot read", from, e))? {
        let e = e.map_err(|e| io("cannot read", from, e))?;
        let src = e.path();
        let dst = to.join(e.file_name());
        if fs::metadata(&src).map(|m| m.is_dir()).unwrap_or(false) {
            copytree(&src, &dst)?;
        } else {
            copy2(&src, &dst)?;
        }
    }
    let m = fs::metadata(from).map_err(|e| io("cannot read", from, e))?;
    fs::set_permissions(to, m.permissions()).map_err(|e| io("cannot set the mode of", to, e))?;
    copy_times(from, to)
}

/// The entries of a folder whose names match, in the folder's own order (as pathlib's glob gives them: hidden names,
/// folders and broken links included; a folder that cannot be read has none).
fn glob(dir: &Path, matches: impl Fn(&[u8]) -> bool) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else { return Vec::new() };
    rd.filter_map(Result::ok).filter(|e| matches(e.file_name().as_bytes())).map(|e| dir.join(e.file_name())).collect()
}

fn packages_in(dir: &Path) -> Vec<PathBuf> {
    glob(dir, |n| n.ends_with(b".pkg.tar.zst"))
}

/// The names in a folder, sorted
fn names_in(dir: &Path) -> R<Vec<OsString>> {
    let rd = fs::read_dir(dir).map_err(|e| io("cannot read", dir, e))?;
    let mut names = Vec::new();
    for e in rd {
        names.push(e.map_err(|e| io("cannot read", dir, e))?.file_name());
    }
    names.sort();
    Ok(names)
}

fn read_json(p: &Path) -> R<Value> {
    let text = fs::read_to_string(p).map_err(|e| io("cannot read", p, e))?;
    serde_json::from_str(&text).map_err(|e| format!("error: {} is not JSON: {e}", shown(p)))
}

// --- 1, 2: sources -------------------------------------------------------------------------------------------------------

/// Each source repository as it is on GitHub. Returns (name, commit), in SOURCES' order.
fn fresh_copies(src: &Path) -> R<Vec<(String, String)>> {
    mkdir_p(src)?;
    let mut heads = Vec::new();
    for name in SOURCES {
        let d = src.join(name);
        let git = || Cmd::new([OsStr::new("git"), OsStr::new("-C"), d.as_os_str()]);
        if !d.join(".git").is_dir() {
            Cmd::new(["git", "clone", "--quiet", &format!("https://github.com/{ORG}/{name}.git")]).arg(&d).run()?;
        } else {
            git().args(["fetch", "--quiet", "origin"]).run()?;
        }
        let branch = strip(&git().args(["symbolic-ref", "--short", "refs/remotes/origin/HEAD"]).text()?).to_string();
        let Some((_, local)) = branch.split_once('/') else {
            return Err(format!("error: {name}: origin's HEAD is {branch:?}, not a remote branch"));
        };
        // the local branch moves with GitHub: recipes that build from this copy (git+file://, heimdall-git, sarina-git,
        // limbo-git) take its branch, not the checkout, so a detached checkout left them building the first clone's
        // commit for days (2026-11-07: Heimdall two days behind, Sarina too)
        git().args(["checkout", "--quiet", "--force", "-B", local, &branch]).run()?;
        // tracked files exactly as committed; ignored build output (the local repo, makepkg's folders) is kept
        git().args(["clean", "--quiet", "-ffd"]).run()?;
        heads.push((name.to_string(), strip(&git().args(["rev-parse", "HEAD"]).text()?).to_string()));
    }
    Ok(heads)
}

// --- 2: building ---------------------------------------------------------------------------------------------------------

fn build(src: &Path, work: &Path, force: bool, dry_run: bool) -> R<(PathBuf, crate::build::Report)> {
    let labyrinth = src.join("Labyrinth_OS");
    // the publish leaves nothing out: the apps that are not on the ISO are in [labyrinth] too
    let mut recipes = crate::build::recipes(&labyrinth, &src.join("Yggdrasil"), Some(&work.join("store")))?;
    // a project that releases almost every day: its newest proven release that is a few days old (LAB-234)
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let mut notify = |title: &str, body: &str| {
        if !dry_run {
            crate::notify::send(title, body, true);
        }
    };
    for line in crate::taken::take_all(&mut recipes, work, now, &crate::taken::GitHub, &mut notify) {
        say(&line);
    }
    let repo_dir = labyrinth.join("repo").join("x86_64");
    let mut settings = crate::build::Settings::new(labyrinth.join("scripts").join("makepkg.conf"), repo_dir.clone(), force);
    // the store's recipes clone Yggdrasil from GitHub on a user's system; here they take the copy step 1 just fetched
    settings.copies = Some(src.to_path_buf());
    Ok((repo_dir, crate::build::build_all(recipes, &settings)?))
}

// --- 4: choosing what to publish -----------------------------------------------------------------------------------------

/// A package's name, version and .PKGINFO lines.
type PkgInfo = (String, String, Vec<(String, String)>);

/// The package's .PKGINFO as (name, version, lines).
fn pkginfo(path: &Path) -> R<PkgInfo> {
    let text = Cmd::new([OsStr::new("bsdtar"), OsStr::new("-xOf"), path.as_os_str(), OsStr::new(".PKGINFO")]).text()?;
    let lines = pkg::pkginfo_lines(&text);
    let need = |k: &str| pkg::field(&lines, k).map(str::to_string).ok_or_else(|| format!("error: {}: no {k} in its .PKGINFO", shown(path)));
    let (name, ver) = (need("pkgname")?, need("pkgver")?);
    Ok((name, ver, lines))
}

fn vercmp(a: &str, b: &str) -> R<i64> {
    let t = Cmd::new(["vercmp", a, b]).text()?;
    strip(&t).replace('_', "").parse::<i64>().map_err(|_| format!("error: vercmp {a} {b} answered {t:?}"))
}

/// What makes a package different to the person installing it (pkg::content_digest).
fn content(path: &Path) -> R<String> {
    let mtree = Cmd::new([OsStr::new("bsdtar"), OsStr::new("-xOf"), path.as_os_str(), OsStr::new(".MTREE")]).bytes(None)?;
    let mtree = Cmd::new(["gzip", "-dc"]).bytes(Some(&mtree))?;
    let mtree = String::from_utf8(mtree).map_err(|_| format!("error: {}: its .MTREE is not UTF-8", shown(path)))?;
    let (_, _, lines) = pkginfo(path)?;
    Ok(pkg::content_digest(&mtree, &lines))
}

/// Whether the package was built in a folder under /home or /root (its .BUILDINFO says where); one without a .BUILDINFO
/// was not.
fn built_at_home(path: &Path) -> R<bool> {
    let info = Cmd::new([OsStr::new("bsdtar"), OsStr::new("-xOf"), path.as_os_str(), OsStr::new(".BUILDINFO")]).text_or_none()?;
    Ok(info.is_some_and(|t| pkg::built_at_home(&t)))
}

/// What the recipes of this publish make.
#[derive(Default)]
struct Ours {
    names: HashSet<String>,
    /// the other names those packages answer to
    provides: HashSet<String>,
}

/// The packages that still have a recipe in the sources of this publish: Labyrinth's own (packages/pkgbuilds), the store's
/// (profile/.../labyrinth/pkgbuilds) and Yggdrasil's (packages/pkgbuilds), by the folder name of each PKGBUILD and by
/// every pkgname it makes. Builds of anything else left in the repository folder from earlier publishes are not published: older names
/// (labyrinth-panel became yggdrasil-panel), and software taken out (2026-11-08: huginn-git, Huginn moved to a private
/// repository, was published again from an old build).
fn with_recipe(labyrinth: &Path) -> R<Ours> {
    let dirs = [
        labyrinth.join("packages").join("pkgbuilds"),
        labyrinth.join("profile/airootfs/usr/share/labyrinth/pkgbuilds"),
        labyrinth.parent().unwrap_or(Path::new("")).join("Yggdrasil").join("packages").join("pkgbuilds"),
    ];
    let mut ours = Ours::default();
    for d in dirs {
        if !d.is_dir() {
            continue;
        }
        for e in fs::read_dir(&d).map_err(|e| io("cannot read", &d, e))? {
            let e = e.map_err(|e| io("cannot read", &d, e))?;
            // a folder without a PKGBUILD is what a recipe taken out left behind (makepkg's output, kept by the working copy)
            let pk = e.path().join("PKGBUILD");
            if pk.is_file() {
                ours.names.insert(e.file_name().to_string_lossy().into_owned());
                let text = fs::read(&pk).map_err(|e| io("cannot read", &pk, e))?;
                let text = String::from_utf8_lossy(&text);
                ours.names.extend(pkg::recipe_pkgnames(&text));
                ours.provides.extend(pkg::recipe_list(&text, "provides").iter().map(|p| pkg::bound(p).name.to_string()));
            }
        }
    }
    Ok(ours)
}

#[derive(Clone, Debug)]
struct Chosen {
    path: PathBuf,
    /// the file already online (from the last publish), not a new build
    published: bool,
    version: String,
    depends: Vec<String>,
    provides: Vec<String>,
}

impl Chosen {
    fn read(path: PathBuf, published: bool) -> R<(String, Chosen)> {
        let (name, version, lines) = pkginfo(&path)?;
        let all = |key: &str| lines.iter().filter(|(k, _)| k == key).map(|(_, v)| v.clone()).collect();
        let (depends, provides) = (all("depend"), all("provides"));
        Ok((name, Chosen { path, published, version, depends, provides }))
    }

    /// Whether this package, called `name`, is what a dependency asks for, as pacman decides it: by its name or a name it
    /// provides; a dependency with a version is met by a provided name only when that has one too.
    fn meets(&self, name: &str, need: &pkg::Bound) -> R<bool> {
        let provided = self.provides.iter().map(|p| pkg::bound(p)).map(|p| (p.name, p.version.map(|(_, v)| v)));
        for (n, version) in std::iter::once((name, Some(self.version.as_str()))).chain(provided) {
            let fits = match (need.version, version) {
                _ if n != need.name => false,
                (None, _) => true,
                (Some(_), None) => false,
                (Some((op, want)), Some(have)) => {
                    let c = vercmp(have, want)?;
                    op.contains('=') && c == 0 || op.contains('>') && c > 0 || op.contains('<') && c < 0
                }
            };
            if fits {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// A package this publish does not take, with why.
#[derive(Debug, PartialEq)]
pub struct Held {
    pub name: String,
    /// "needs labyrinth-boot-stub, which was not built"
    pub why: String,
    /// its last published build stays online (else it was never published)
    pub kept: bool,
}

/// What this publish holds, by package name: of each package the newest build, or the published one when the newest build
/// is the same program at the same version (and the published one was not built at home). A new version (a release) is
/// always published, so every installed system shows it. Then what needs a package that is not there is held back.
fn choose(labyrinth: &Path, repo_dir: &Path, published_dir: &Path) -> R<(BTreeMap<String, Chosen>, Vec<Held>)> {
    let ours = with_recipe(labyrinth)?;
    let mut newest: BTreeMap<String, Chosen> = BTreeMap::new();
    for f in packages_in(repo_dir) {
        let (name, c) = Chosen::read(f, false)?;
        if !ours.names.contains(&name) {
            continue;
        }
        let newer = match newest.get(&name) {
            None => true,
            Some(n) => vercmp(&c.version, &n.version)? > 0,
        };
        if newer {
            newest.insert(name, c);
        }
    }
    let mut published: BTreeMap<String, Chosen> = BTreeMap::new();
    if published_dir.is_dir() {
        for f in packages_in(published_dir) {
            let (name, c) = Chosen::read(f, true)?;
            published.insert(name, c);
        }
    }
    // a package with no build here at all (its build failed in a new work folder) keeps the published one
    let mut chosen: BTreeMap<String, Chosen> = published
        .iter()
        .filter(|(n, _)| ours.names.contains(*n) && !newest.contains_key(*n))
        .map(|(n, c)| (n.clone(), c.clone()))
        .collect();
    let mut retooled: Vec<String> = Vec::new();
    for (name, new) in newest {
        let (ver, f) = (&new.version, &new.path);
        let pick = match published.get(&name) {
            Some(old) if vercmp(ver, &old.version)? <= 0 => {
                let (old_ver, old_f) = (&old.version, &old.path);
                if f != old_f && content(f)? != content(old_f)? {
                    if toolchain_of(f)? != toolchain_of(old_f)? {
                        // the same sources built with another compiler or C library: nothing new for installed systems
                        retooled.push(name.clone());
                    } else {
                        // the build number did not move although the program did: its recipe's _version line misses a folder
                        // it is built from, and installed systems would never get this change
                        say(&format!(
                            "warning: {name} {ver} differs from the published {old_ver} but is not newer: not published (does its \
                             recipe's _version line name every folder it is built from? docs/VERSIONING.md)"
                        ));
                    }
                }
                old.clone()
            }
            Some(old)
                if pkg::release_of(ver) == pkg::release_of(&old.version)
                    && content(f)? == content(&old.path)?
                    && !built_at_home(&old.path)? =>
            {
                old.clone()
            }
            _ => new,
        };
        chosen.insert(name, pick);
    }
    if !retooled.is_empty() {
        say(&format!(
            "{} built again with another toolchain and nothing else new, so their published builds stay: {}",
            retooled.len(),
            retooled.join(", ")
        ));
    }
    let held = hold_back(&mut chosen, &published, &ours)?;
    Ok((chosen, held))
}

/// Takes the packages back out that need one of ours which this publish does not have: pacman refuses a whole update when one
/// package in it has a dependency no repository offers, so labyrinth-tools published without labyrinth-boot-stub would stop
/// every installed system's updates until the next good publish (LAB-155). The last published build stays in its place; one
/// that was never published stays out. That can leave the next one without what it needs, so this goes round until nothing
/// changes. A dependency on a name that Arch's packages have as well (sudo, coreutils, which ours provide) counts too: such a
/// package is then late, which is told, rather than broken.
fn hold_back(chosen: &mut BTreeMap<String, Chosen>, published: &BTreeMap<String, Chosen>, ours: &Ours) -> R<Vec<Held>> {
    let mut held: Vec<Held> = Vec::new();
    loop {
        let mut unmet = None;
        'packages: for (name, c) in chosen.iter() {
            for need in &c.depends {
                let need = pkg::bound(need);
                if !(ours.names.contains(need.name) || ours.provides.contains(need.name)) {
                    continue;
                }
                let mut met = false;
                for (n, other) in chosen.iter() {
                    met = met || other.meets(n, &need)?;
                }
                // what is online stays as it is: it is told once, below
                if !met && !(c.published && held.iter().any(|h| h.name == *name)) {
                    unmet = Some((name.clone(), c.published, need_text(&need, chosen, &held)));
                    break 'packages;
                }
            }
        }
        let Some((name, online, why)) = unmet else { return Ok(held) };
        let kept = match published.get(&name) {
            Some(old) => {
                chosen.insert(name.clone(), old.clone());
                true
            }
            None => {
                chosen.remove(&name);
                false
            }
        };
        let what = match (online, kept) {
            (true, _) => "ALREADY PUBLISHED, but",
            (false, true) => "HELD BACK, its last published build stays:",
            (false, false) => "HELD BACK, not published yet:",
        };
        say(&format!("{name}: {what} it {why}"));
        held.push(Held { name, why, kept });
    }
}

/// Why a dependency is not met: "needs labyrinth-boot-stub, which was not built".
fn need_text(need: &pkg::Bound, chosen: &BTreeMap<String, Chosen>, held: &[Held]) -> String {
    let text = need.version.map_or_else(|| need.name.to_string(), |(op, v)| format!("{}{op}{v}", need.name));
    let because = match chosen.get(need.name) {
        Some(c) => format!("and {} is {}", need.name, c.version),
        None if held.iter().any(|h| h.name == need.name) => "which is held back too".to_string(),
        None => "which was not built".to_string(),
    };
    format!("needs {text}, {because}")
}

/// The toolchain a package was built with (pkg::toolchain), from its .BUILDINFO; nothing for a package without one.
fn toolchain_of(path: &Path) -> R<Vec<String>> {
    let info = Cmd::new([OsStr::new("bsdtar"), OsStr::new("-xOf"), path.as_os_str(), OsStr::new(".BUILDINFO")]).text_or_none()?;
    Ok(info.map(|t| pkg::toolchain(&t)).unwrap_or_default())
}

// --- 5: signing ----------------------------------------------------------------------------------------------------------

fn stage(ctx: &Ctx, chosen: &BTreeMap<String, Chosen>, stage_dir: &Path) -> R<()> {
    if stage_dir.exists() {
        rmtree(stage_dir)?;
    }
    mkdir_new(stage_dir)?;
    let mut staged_all: Vec<OsString> = Vec::new();
    for c in chosen.values() {
        let f = &c.path;
        let raw = f.file_name().unwrap_or_default();
        let online = match raw.to_str() {
            Some(n) if pkg::safe_name(&pkg::online_name(n)) => pkg::online_name(n),
            _ => return Err(format!("error: {}: GitHub would rename this file; pacman could not find it", raw.to_string_lossy())),
        };
        let staged = stage_dir.join(&online);
        let staged_sig = stage_dir.join(format!("{online}.sig"));
        copy2(f, &staged)?;
        let mut sig_name = raw.to_os_string();
        sig_name.push(".sig");
        let sig = f.with_file_name(sig_name);
        if sig.is_file() && f.parent() != Some(stage_dir) {
            copy2(&sig, &staged_sig)?;
        }
        // A signature found beside the package may belong to an earlier build of the same file name (2026-11-08: the
        // store's apps are copied into the repository after build-local-packages.sh signed what was there): check it, and
        // sign the package itself when there is none or it does not match.
        let verify = || ctx.gpg([OsStr::new("--batch"), OsStr::new("--verify"), staged_sig.as_os_str(), staged.as_os_str()]);
        let good = staged_sig.is_file() && verify().quiet_ok()?;
        if !good {
            ctx.gpg(["--batch", "--yes", "--local-user", KEY, "--detach-sign", "--no-armor", "--output"])
                .arg(&staged_sig)
                .arg(&staged)
                .run()?;
        }
        verify().quiet()?;
        staged_all.push(staged.into_os_string());
    }
    staged_all.sort();
    let db = stage_dir.join(format!("{REPO_NAME}.db.tar.gz"));
    Cmd::new(["repo-add", "--quiet", "--sign", "--key", KEY]).arg(&db).args(&staged_all).env("GNUPGHOME", &ctx.gnupg).run()?;
    // pacman asks for labyrinth.db and labyrinth.files: repo-add makes those as links, and a release holds files only
    for base in [format!("{REPO_NAME}.db"), format!("{REPO_NAME}.files")] {
        for ext in ["", ".sig"] {
            let link = stage_dir.join(format!("{base}{ext}"));
            let target = stage_dir.join(format!("{base}.tar.gz{ext}"));
            if link.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink()) {
                fs::remove_file(&link).map_err(|e| io("cannot remove", &link, e))?;
            }
            copy2(&target, &link)?;
            fs::remove_file(&target).map_err(|e| io("cannot remove", &target, e))?;
        }
    }
    for old in glob(stage_dir, |n| n.windows(4).any(|w| w == b".old")) {
        fs::remove_file(&old).map_err(|e| io("cannot remove", &old, e))?;
    }
    Ok(())
}

/// The security bulletins as one signed list (src/bulletins.rs). A page that cannot be read stops the list, not the packages: the
/// last one stays, and the log says why.
fn stage_bulletins(ctx: &Ctx, key: &str, folder: &Path, published_dir: &Path, stage_dir: &Path) -> R<()> {
    let (file, sig) = (bulletins::FILE.to_string(), format!("{}.sig", bulletins::FILE));
    let staged = stage_dir.join(&file);
    match bulletins::list(folder) {
        Ok(list) => {
            fs::write(&staged, list).map_err(|e| io("cannot write", &staged, e))?;
            ctx.gpg(["--batch", "--yes", "--local-user", key, "--detach-sign", "--no-armor", "--output"])
                .arg(stage_dir.join(&sig))
                .arg(&staged)
                .run()
        }
        Err(why) => {
            say(&format!("{why}; the list of security bulletins stays as it was"));
            for name in [&file, &sig] {
                let old = published_dir.join(name);
                if old.is_file() {
                    copy2(&old, &stage_dir.join(name))?;
                }
            }
            Ok(())
        }
    }
}

// --- 6: uploading --------------------------------------------------------------------------------------------------------

fn release_notes() -> String {
    format!(
        "Labyrinth OS's package repository: Labyrinth's own software, signed with the Labyrinth key ({KEY}, in the \
         labyrinth-keyring package). Installed systems use it through [labyrinth] in /etc/pacman.conf. Not meant for \
         downloading by hand. Filled by labyrinth-publish-repo (packages/publish-repo)."
    )
}

/// GitHub's own program, and how long to wait before each time it is asked again.
struct Gh {
    program: OsString,
    pauses: Vec<Duration>,
}

impl Gh {
    fn new() -> Gh {
        Gh { program: "gh".into(), pauses: [20, 60, 180].map(Duration::from_secs).into() }
    }

    /// `gh release SUB packages ...`: its output, or what it said. An answer that is GitHub's or the network's trouble, and says
    /// nothing about what was asked, does not count until it has come once more after the last pause.
    fn release<S: AsRef<OsStr>>(&self, sub: &str, args: &[S]) -> R<Result<String, String>> {
        let cmd = Cmd::new([self.program.as_os_str(), "release".as_ref(), sub.as_ref(), TAG.as_ref(), "-R".as_ref(), GH_REPO.as_ref()]);
        let cmd = cmd.args(args);
        for pause in &self.pauses {
            match cmd.said()? {
                Err(why) if passing(&why) => {
                    say(&format!("GitHub did not do it (release {sub}: {why}); asking again in {} seconds", pause.as_secs()));
                    std::thread::sleep(*pause);
                }
                other => return Ok(other),
            }
        }
        cmd.said()
    }

    /// The same where nothing goes on without it.
    fn must<S: AsRef<OsStr>>(&self, what: &str, sub: &str, args: &[S]) -> R<String> {
        self.release(sub, args)?.map_err(|why| format!("error: {what}: {why}"))
    }
}

/// Whether what gh said is trouble that passes: GitHub's own (5xx), or the network's.
pub(crate) fn passing(why: &str) -> bool {
    const SAID: [&str; 9] = [
        "http 5",
        "connection reset",
        "connection refused",
        "no such host",
        "timeout",
        "timed out",
        "unexpected eof",
        "deadline exceeded",
        "network is unreachable",
    ];
    let why = why.to_lowercase();
    SAID.iter().any(|s| why.contains(s))
}

fn release_assets(gh: &Gh) -> R<BTreeSet<String>> {
    let text = match gh.release("view", &["--json", "assets"])? {
        Ok(text) => text,
        // (only this: a release that could not be asked for is there all the same)
        Err(why) if why.contains("release not found") => {
            say(&format!("making the release {TAG}"));
            let new = ["--title", "Package repository", "--notes", &release_notes(), "--latest=false"];
            gh.must("GitHub did not make the release", "create", &new)?;
            return Ok(BTreeSet::new());
        }
        Err(why) => return Err(format!("error: GitHub does not say what is online: {why}")),
    };
    let bad = || format!("error: gh release view {TAG} answered something else than the release's assets");
    let j: Value = serde_json::from_str(&text).map_err(|_| bad())?;
    let assets = j.get("assets").and_then(Value::as_array).ok_or_else(bad)?;
    assets.iter().map(|a| a.get("name").and_then(Value::as_str).map(str::to_string).ok_or_else(bad)).collect()
}

/// published.json's "files" as the script read them, set(...) of whatever is there.
fn previous_files(state: &Path) -> R<BTreeSet<String>> {
    if !state.is_file() {
        return Ok(BTreeSet::new());
    }
    let bad = || format!("error: {} has no list of files", shown(state));
    match read_json(state)?.get("files").ok_or_else(bad)? {
        Value::Array(a) => {
            let mut s = BTreeSet::new();
            for v in a {
                match v {
                    Value::String(n) => {
                        s.insert(n.clone());
                    }
                    Value::Array(_) | Value::Object(_) => return Err(bad()),
                    _ => {}
                }
            }
            Ok(s)
        }
        Value::String(n) => Ok(n.chars().map(String::from).collect()),
        Value::Object(o) => Ok(o.keys().cloned().collect()),
        _ => Err(bad()),
    }
}

/// Puts what is new online, the database last. Comes back with this publish's files, and with those that were online before it.
fn upload(gh: &Gh, stage_dir: &Path) -> R<(Vec<String>, BTreeSet<String>)> {
    let have = release_assets(gh)?;
    let mut files: Vec<String> = Vec::new();
    for n in names_in(stage_dir)? {
        if stage_dir.join(&n).is_file() {
            files.push(n.into_string().map_err(|n| format!("error: {} is not a name GitHub keeps", n.to_string_lossy()))?);
        }
    }
    // (these keep their names from publish to publish: they always go up again. The list of bulletins is one of them)
    let is_db = |n: &str| [&format!("{REPO_NAME}.db"), &format!("{REPO_NAME}.files"), bulletins::FILE].iter().any(|s| n.starts_with(*s));
    let db_files: Vec<&String> = files.iter().filter(|n| is_db(n)).collect();
    let pkgs: Vec<&String> = files.iter().filter(|n| !is_db(n)).collect();
    let new: Vec<&&String> = pkgs.iter().filter(|n| !have.contains(n.as_str())).collect();
    say(&format!("uploading {} new file(s) of {}", new.len(), pkgs.len()));
    let upload = |what: &str, names: Vec<PathBuf>| {
        let args: Vec<OsString> = std::iter::once("--clobber".into()).chain(names.into_iter().map(PathBuf::into_os_string)).collect();
        gh.must(what, "upload", &args).map(drop)
    };
    for batch in new.chunks(20) {
        upload("the packages could not be uploaded, so nothing new is online", batch.iter().map(|n| stage_dir.join(n)).collect())?;
    }
    say("uploading the database");
    upload("the database could not be uploaded", db_files.iter().map(|n| stage_dir.join(n)).collect())?;
    Ok((files, have))
}

/// What neither this publish nor the one before it holds goes. What GitHub does not remove is in nobody's way, and the next publish
/// tries again.
fn remove_old(gh: &Gh, have: &BTreeSet<String>, files: &[String], previous: &BTreeSet<String>) -> R<()> {
    let old: Vec<&String> = have.iter().filter(|n| !files.contains(n) && !previous.contains(*n)).collect();
    for (n, name) in old.iter().enumerate() {
        if let Err(why) = gh.release("delete-asset", &[name.as_str(), "--yes"])? {
            say(&format!("{name} is still online: {why}"));
            // (it was asked long enough: the others would take as long each)
            if passing(&why) {
                say(&format!("{} old file(s) stay online until the next publish", old.len() - n));
                break;
            }
        }
    }
    Ok(())
}

/// What the next publish compares against: this one's packages and `published.json`. The old ones go when the new ones are there.
fn write_down(work: &Path, stage_dir: &Path, heads: &[(String, String)], files: &[String]) -> R<()> {
    let (published, new, state) = (work.join("published"), work.join("published.new"), work.join("published.json"));
    if new.exists() {
        rmtree(&new)?;
    }
    copytree(stage_dir, &new)?;
    if published.exists() {
        rmtree(&published)?;
    }
    fs::rename(&new, &published).map_err(|e| io("cannot rename", &new, e))?;
    fs::write(&state, state_json(heads, files)).map_err(|e| io("cannot write", &state, e))
}

/// What a publish left behind: the packages that did not build and those held back; of both the last published builds stay.
#[derive(Default)]
pub struct Left {
    pub failed: Vec<Failure>,
    pub held: Vec<Held>,
}

/// `left` is filled as soon as it is known, so that it can be told when the publish stops later too.
pub fn publish(opts: &Options, left: &mut Left) -> R<()> {
    let ctx = Ctx { work: work_dir(), gnupg: gnupg_home() };
    if !ctx.gpg(["--batch", "--list-secret-keys", KEY]).quiet_ok()? {
        return Err(format!(
            "error: the signing key {KEY} is not in {} (see the README next to its backup on Proton Drive)",
            ctx.gnupg.to_string_lossy()
        ));
    }
    let work = &ctx.work;
    mkdir_p(work)?;
    let _lock = hold_lock(work)?;
    let state = work.join("published.json");
    let src = work.join("src");
    let heads = fresh_copies(&src)?;
    let mut same_heads = false;
    if state.is_file() {
        let last = read_json(&state)?;
        let Value::Object(last) = last else { return Err(format!("error: {} is not a JSON object", shown(&state))) };
        let now: serde_json::Map<String, Value> = heads.iter().map(|(k, v)| (k.clone(), Value::String(v.clone()))).collect();
        same_heads = last.get("heads") == Some(&Value::Object(now));
    }
    // the builds come first even when the five sources did not change: the store's apps come from other repositories
    // (Icarus, Kairos, ...), and a build that failed last time is tried again
    let (repo_dir, report) = build(&src, work, opts.force, opts.dry_run)?;
    left.failed = report.failed;
    // a newer release of a pinned upstream project is told once, on the desktop and in the journal (LAB-41)
    if !opts.dry_run {
        let recipes = src.join("Labyrinth_OS").join("packages").join("pkgbuilds");
        let mut notify = |title: &str, body: &str| {
            crate::notify::send(title, body, false);
        };
        for line in crate::pins::tell_new(&recipes, &work.join("pins-told.json"), &crate::pins::ask_newest, &mut notify) {
            say(&line);
        }
    }
    if same_heads && report.built.is_empty() && !opts.force {
        say("nothing changed since the last publish");
        return Ok(());
    }
    let published_dir = work.join("published");
    let (chosen, held) = choose(&src.join("Labyrinth_OS"), &repo_dir, &published_dir)?;
    left.held = held;
    let stage_dir = work.join("stage");
    stage(&ctx, &chosen, &stage_dir)?;
    stage_bulletins(&ctx, KEY, &src.join("Labyrinth_OS").join("security"), &published_dir, &stage_dir)?;
    let changed: Vec<&str> = chosen.iter().filter(|(_, c)| !c.published).map(|(n, _)| n.as_str()).collect();
    let listed = if changed.is_empty() { "none".to_string() } else { changed.join(", ") };
    say(&format!("{} packages, {} new or changed: {listed}", chosen.len(), changed.len()));
    if opts.dry_run {
        say(&format!("dry run: nothing uploaded; the signed repository is in {}", shown(&stage_dir)));
        return Ok(());
    }
    let previous = previous_files(&state)?;
    let gh = Gh::new();
    let (files, have) = upload(&gh, &stage_dir)?;
    // before anything else can stop this: it is online (LAB-226)
    write_down(work, &stage_dir, &heads, &files)?;
    say(&format!("published: https://github.com/{GH_REPO}/releases/tag/{TAG}"));
    remove_old(&gh, &have, &files, &previous)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A recipe taken out leaves its folder behind in the publish's working copy (makepkg's output is ignored by git and kept):
    /// such a folder is no recipe, or the package would be published again from its old build (2026-11-29: yggdrasil-xmove).
    #[test]
    fn a_folder_without_a_recipe_is_no_recipe() {
        let dir = std::env::temp_dir().join(format!("publish-recipes-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let recipes = dir.join("Labyrinth_OS/packages/pkgbuilds");
        fs::create_dir_all(recipes.join("kept-tool")).unwrap();
        fs::write(recipes.join("kept-tool/PKGBUILD"), "pkgname=('kept-tool' 'kept-tool-extras')\npkgver=1\n").unwrap();
        fs::create_dir_all(recipes.join("removed-tool")).unwrap();
        fs::write(recipes.join("removed-tool/removed-tool-1.0-1-x86_64.pkg.tar.zst"), "an old build").unwrap();
        let names = with_recipe(&dir.join("Labyrinth_OS")).unwrap().names;
        assert!(names.contains("kept-tool") && names.contains("kept-tool-extras"), "{names:?}");
        assert!(!names.contains("removed-tool"), "a leftover folder is no recipe: {names:?}");
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Packages by name: (version, what it needs, what it provides).
    fn packages(list: &[(&str, &str, &[&str], &[&str])], published: bool) -> BTreeMap<String, Chosen> {
        let all = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        list.iter()
            .map(|(name, version, depends, provides)| {
                let path = PathBuf::from(format!("{name}-{version}{}", if published { "-published" } else { "" }));
                (name.to_string(), Chosen { path, published, version: version.to_string(), depends: all(depends), provides: all(provides) })
            })
            .collect()
    }

    fn ours(names: &[&str], provides: &[&str]) -> Ours {
        let set = |l: &[&str]| l.iter().map(|s| s.to_string()).collect();
        Ours { names: set(names), provides: set(provides) }
    }

    fn versions(chosen: &BTreeMap<String, Chosen>) -> Vec<String> {
        chosen.iter().map(|(n, c)| format!("{n} {}{}", c.version, if c.published { " (published)" } else { "" })).collect()
    }

    /// labyrinth-tools needs the new labyrinth-boot-stub, whose build failed: the published labyrinth-tools stays.
    #[test]
    fn a_package_whose_need_was_not_built_is_held_back() {
        let old = packages(&[("tools", "1-1", &["glibc"], &[]), ("panel", "1-1", &[], &[])], true);
        let mut chosen = packages(&[("tools", "1-2", &["glibc", "stub"], &[]), ("panel", "1-2", &["tools"], &[])], false);
        let held = hold_back(&mut chosen, &old, &ours(&["tools", "panel", "stub"], &[])).unwrap();
        assert_eq!(versions(&chosen), ["panel 1-2", "tools 1-1 (published)"], "glibc is not ours, and the published tools serve panel");
        assert_eq!(held, [Held { name: "tools".into(), why: "needs stub, which was not built".into(), kept: true }]);
    }

    #[test]
    fn holding_back_goes_through_a_chain() {
        // a needs b needs c, c was not built; of b nothing was ever published, of a an older build
        let old = packages(&[("a", "1-1", &[], &[])], true);
        let new = [("a", "2-1", &["b"] as &[&str], &[] as &[&str]), ("b", "2-1", &["c"], &[]), ("d", "2-1", &[], &[])];
        let mut chosen = packages(&new, false);
        let held = hold_back(&mut chosen, &old, &ours(&["a", "b", "c", "d"], &[])).unwrap();
        assert_eq!(versions(&chosen), ["a 1-1 (published)", "d 2-1"]);
        let told: Vec<(&str, &str, bool)> = held.iter().map(|h| (h.name.as_str(), h.why.as_str(), h.kept)).collect();
        assert_eq!(told, [("b", "needs c, which was not built", false), ("a", "needs b, which is held back too", true)]);
        // with an older c still online, everything goes out
        let old = packages(&[("c", "1-1", &[], &[])], true);
        let mut chosen = packages(&new, false);
        chosen.extend(old.clone());
        assert!(hold_back(&mut chosen, &old, &ours(&["a", "b", "c", "d"], &[])).unwrap().is_empty());
        assert_eq!(versions(&chosen), ["a 2-1", "b 2-1", "c 1-1 (published)", "d 2-1"]);
    }

    #[test]
    fn a_provided_name_and_a_version_bound_count_as_pacman_counts_them() {
        let all = ours(&["app", "saga-git"], &["saga", "saga-md"]);
        let met = |need: &str, version: &str, provides: &[&str]| {
            let mut chosen = packages(&[("app", "1-1", &[need], &[]), ("saga-git", version, &[], provides)], false);
            hold_back(&mut chosen, &BTreeMap::new(), &all).unwrap().pop().map(|h| h.why)
        };
        assert_eq!(met("saga", "1.0-3", &["saga"]), None);
        assert_eq!(met("saga-md", "1.0-3", &["saga"]), Some("needs saga-md, which was not built".into()));
        assert_eq!(met("saga-git>=1.0", "1.0-3", &[]), None);
        assert_eq!(met("saga-git=1.0", "1.0-3", &[]), None, "a bound without a build number means any");
        assert_eq!(met("saga-git<1.0", "0.9-1", &[]), None);
        assert_eq!(met("saga-git>=1:1.0", "1.0-3", &[]), Some("needs saga-git>=1:1.0, and saga-git is 1.0-3".into()));
        assert_eq!(met("saga>1.0", "1.0-3", &["saga=1.1"]), None);
        assert_eq!(met("saga>1.0", "1.1-1", &["saga"]), Some("needs saga>1.0, which was not built".into()), "no version to compare");
    }

    /// What is online with an unmet need already (published before this check) is told once and stays: there is nothing older.
    #[test]
    fn a_published_package_is_never_taken_down() {
        let old = packages(&[("tools", "1-2", &["stub"], &[])], true);
        let mut chosen = old.clone();
        let held = hold_back(&mut chosen, &old, &ours(&["tools", "stub"], &[])).unwrap();
        assert_eq!(versions(&chosen), ["tools 1-2 (published)"]);
        assert_eq!(held.len(), 1);
    }

    /// The choice on real package files: the holder built and never published, its need missing; then the need online only.
    #[test]
    fn the_choice_holds_back_and_keeps_what_is_online() {
        let dir = std::env::temp_dir().join(format!("publish-choose-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let recipe = |name: &str, text: &str| {
            let d = dir.join("Labyrinth_OS/packages/pkgbuilds").join(name);
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("PKGBUILD"), text).unwrap();
        };
        recipe("tools", "pkgname=tools\npackage() {\n  depends+=('stub')\n}\n");
        recipe("stub", "pkgname=stub\n");
        let package = |folder: &str, name: &str, version: &str, more: &str| {
            let d = dir.join(folder);
            let files = dir.join("files");
            fs::create_dir_all(&d).unwrap();
            fs::create_dir_all(&files).unwrap();
            fs::write(files.join(".PKGINFO"), format!("pkgname = {name}\npkgver = {version}\n{more}")).unwrap();
            let mtree = Cmd::new(["gzip", "-c"]).bytes(Some(format!("#mtree\n./usr/bin/{name} mode=755\n").as_bytes())).unwrap();
            fs::write(files.join(".MTREE"), mtree).unwrap();
            let file = d.join(format!("{name}-{version}-any.pkg.tar.zst"));
            Cmd::new(["bsdtar", "--zstd", "-cf"]).arg(&file).arg("-C").arg(&files).args([".PKGINFO", ".MTREE"]).run().unwrap();
        };
        let run = || choose(&dir.join("Labyrinth_OS"), &dir.join("repo"), &dir.join("published")).unwrap();
        package("repo", "tools", "1-2", "depend = stub\n");
        package("repo", "gone", "1-1", "");
        let (chosen, held) = run();
        assert!(chosen.is_empty(), "tools was never published, and gone has no recipe: {:?}", versions(&chosen));
        assert_eq!((held.len(), held[0].kept), (1, false));
        package("published", "tools", "1-1", "");
        let (chosen, held) = run();
        assert_eq!((versions(&chosen), held.len()), (vec!["tools 1-1 (published)".to_string()], 1));
        // the stub's last build is online and no longer in the work folder: it stays online, and tools goes out
        package("published", "stub", "1-1", "");
        package("published", "gone", "1-1", "");
        let (chosen, held) = run();
        assert_eq!((versions(&chosen), held.len()), (vec!["stub 1-1 (published)".to_string(), "tools 1-2".to_string()], 0));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_second_publish_is_refused_while_one_runs() {
        let dir = std::env::temp_dir().join(format!("publish-lock-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let first = hold_lock(&dir).expect("the first publish takes the lock");
        let second = hold_lock(&dir).expect_err("a second publish must be refused");
        assert!(second.contains("another publish is running"), "{second}");
        drop(first);
        // Another test's program started while the lock file was open holds a copy of it until its own exec (flock locks go with
        // the open file, and a forked child shares it for that moment), so the lock may still be held for an instant: LAB-73's
        // flake on 15569f6. The publish itself starts nothing while it takes the lock.
        let mut free = hold_lock(&dir);
        for _ in 0..100 {
            if free.is_ok() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
            free = hold_lock(&dir);
        }
        free.expect("free again once the first has ended");
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A stand-in gh: it writes down what it was asked and does what `body` says; and the folder it is in.
    fn gh(tag: &str, body: &str) -> (Gh, PathBuf) {
        let dir = std::env::temp_dir().join(format!("publish-gh-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("stage")).unwrap();
        for f in ["labyrinth.db", "new-2.pkg", "same-1.pkg", "security.json"] {
            fs::write(dir.join("stage").join(f), f).unwrap();
        }
        let program = dir.join("gh");
        crate::cmd::stand_in(
            &program,
            &format!("cd '{}'; echo \"$2 $6 $7\" >> asked; echo \"$*\" > args; n=$(grep -c \"^$2 \" asked)\n{body}", dir.display()),
        );
        (Gh { program: program.into_os_string(), pauses: vec![Duration::ZERO; 2] }, dir)
    }

    fn asked(dir: &Path, what: &str) -> usize {
        fs::read_to_string(dir.join("asked")).unwrap_or_default().lines().filter(|l| l.starts_with(what)).count()
    }

    const ONLINE: &str = r#"[ $2 != view ] || echo '{"assets": [{"name": "labyrinth.db"}, {"name": "same-1.pkg"}, {"name": "last-1.pkg"},
        {"name": "old-1.pkg"}, {"name": "old-2.pkg"}, {"name": "security.json"}]}'"#;
    const TROUBLE: &str = "{ echo 'HTTP 502: Server Error (https://api.github.com/)' >&2; exit 1; }";

    /// LAB-226: one answer 502 ended a publish that was online already.
    #[test]
    fn an_answer_that_passes_is_asked_for_again() {
        let (g, dir) = gh("again", &format!("[ $n -gt 2 ] || {TROUBLE}\n{ONLINE}"));
        let (files, have) = upload(&g, &dir.join("stage")).unwrap();
        assert_eq!((files.len(), have.len()), (4, 6));
        assert_eq!((asked(&dir, "view"), asked(&dir, "upload"), asked(&dir, "create")), (3, 4, 0), "the third answer counts");
        let last = fs::read_to_string(dir.join("args")).unwrap();
        assert!(
            last.contains("/labyrinth.db") && last.contains("/security.json"),
            "online under these names already, and still sent: {last}"
        );
        fs::remove_dir_all(&dir).unwrap();
        // one that does not pass counts at once, and so does the last
        let (g, dir) = gh("refused", "echo 'HTTP 401: Bad credentials' >&2; exit 1");
        assert!(upload(&g, &dir.join("stage")).is_err_and(|e| e.contains("401")) && asked(&dir, "view") == 1);
        fs::remove_dir_all(&dir).unwrap();
        let (g, dir) = gh("down", TROUBLE);
        assert!(upload(&g, &dir.join("stage")).is_err_and(|e| e.contains("502")) && asked(&dir, "view") == 3);
        assert_eq!(asked(&dir, "create"), 0, "a release nobody could ask for is not made anew");
        fs::remove_dir_all(&dir).unwrap();
        let (g, dir) = gh("none", "[ $2 != view ] || { echo 'release not found' >&2; exit 1; }");
        assert!(upload(&g, &dir.join("stage")).is_ok_and(|(_, have)| have.is_empty()) && asked(&dir, "create") == 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn old_files_that_stay_do_not_make_a_publish_a_failed_one() {
        let previous = BTreeSet::from(["last-1.pkg".to_string()]);
        for (tag, says, times) in [("stays", TROUBLE, 3), ("gone", "{ echo 'asset not found' >&2; exit 1; }", 2), ("goes", ":", 2)] {
            let (g, dir) = gh(tag, &format!("[ $2 != delete-asset ] || {says}\n{ONLINE}"));
            let (files, have) = upload(&g, &dir.join("stage")).unwrap();
            assert_eq!(remove_old(&g, &have, &files, &previous), Ok(()));
            assert_eq!(asked(&dir, "delete-asset"), times, "{tag}");
            assert_eq!(asked(&dir, "delete-asset old-1.pkg --yes") + asked(&dir, "delete-asset old-2.pkg --yes"), times, "{tag}");
            fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// The list is signed anew each time; a page that cannot be read leaves the last one, with its signature.
    #[test]
    fn a_bad_bulletin_keeps_the_list_from_before() {
        let d = std::env::temp_dir().join(format!("lpr-st-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        for f in ["g", "security", "published", "stage"] {
            fs::create_dir_all(d.join(f)).unwrap();
        }
        fs::set_permissions(d.join("g"), std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        let ctx = Ctx { work: d.clone(), gnupg: d.join("g").into_os_string() };
        ctx.gpg(["--batch", "--passphrase", "", "--quick-generate-key", "Made up", "ed25519", "sign", "never"]).quiet().unwrap();
        let run = || stage_bulletins(&ctx, "Made up", &d.join("security"), &d.join("published"), &d.join("stage"));
        run().unwrap();
        let (list, sig) = (d.join("stage/security.json"), d.join("stage/security.json.sig"));
        let good = || ctx.gpg([OsStr::new("--batch"), OsStr::new("--verify"), sig.as_os_str(), list.as_os_str()]).quiet_ok().unwrap();
        assert!(good() && fs::read_to_string(&list).unwrap() == "[]\n");

        for f in [&list, &sig] {
            fs::rename(f, d.join("published").join(f.file_name().unwrap())).unwrap();
        }
        fs::write(d.join("security/LSB-2027-001.md"), "no title").unwrap();
        run().unwrap();
        assert!(good(), "the last list, with its signature");
        for f in ["published/security.json", "published/security.json.sig", "stage/security.json", "stage/security.json.sig"] {
            fs::remove_file(d.join(f)).unwrap();
        }
        run().unwrap();
        assert!(!list.exists(), "there was none before");
        let _ = Cmd::new(["gpgconf", "--kill", "all"]).env("GNUPGHOME", d.join("g")).quiet();
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn what_is_online_is_written_down_for_the_next_publish() {
        let (_, dir) = gh("down-state", "");
        fs::create_dir_all(dir.join("published")).unwrap();
        fs::write(dir.join("published/last-1.pkg"), "").unwrap();
        // (left by one that was ended while it copied)
        fs::create_dir_all(dir.join("published.new/half")).unwrap();
        write_down(&dir, &dir.join("stage"), &[("Limbo".into(), "abc".into())], &["new-2.pkg".into()]).unwrap();
        assert_eq!(names_in(&dir.join("published")).unwrap().len(), 4);
        assert!(!dir.join("published.new").exists() && !dir.join("published/last-1.pkg").exists());
        assert_eq!(previous_files(&dir.join("published.json")), Ok(BTreeSet::from(["new-2.pkg".to_string()])));
        fs::remove_dir_all(&dir).unwrap();
    }
}
