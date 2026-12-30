//! Releases the publish takes by itself (LAB-234). A recipe for a project that releases almost every day would be behind for
//! ever if each version were typed in by hand. It says so with two lines:
//!
//! ```text
//! _takes_releases_after=3                       # days a release has been out, unchanged, before it is taken
//! _built_by=.github/workflows/release.yml       # the project's workflow that must have built the file
//! ```
//!
//! Before the builds the publish looks for the newest final release that is old enough and newer than the recipe's own
//! version, downloads its file and takes it only when GitHub's build record (an attestation: `gh attestation verify`) says that
//! this workflow of this project built exactly this file from this version's tag, on GitHub's own computer, and the checksum
//! GitHub lists is the file's. The recipe is then built from a copy with that version and checksum, so makepkg checks the
//! file once more. Whatever is not proven is not taken: the last good version stays, and a notification says it once.
//!
//! The wait is for the project's own people and everybody else to notice a bad release first; the record is against a file
//! that was put there by somebody who only got hold of the release page. Neither helps against a project that turns bad and keeps
//! quiet about it: whoever adds such a recipe looks at the project first.
//!
//! The copy is outside the checkout, because a changed file in the checkout is part of the key of every recipe in it.

use crate::build::Recipe;
use crate::cmd::{Cmd, R};
use crate::pins::{ask_github, compare};
use crate::publish::passing;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

/// The largest file taken, in bytes; a program of a few hundred megabytes at most.
const LARGEST: &str = "1073741824";

/// A recipe that takes its project's releases by itself.
#[derive(Debug, Clone, PartialEq)]
pub struct Taker {
    /// the project on GitHub, "owner/name"
    pub repo: String,
    /// the recipe's own pkgver
    pub pinned: String,
    /// how many days a release must have been out, unchanged
    pub days: u64,
    /// the workflow that must have built the file
    pub workflow: String,
    /// the tag and the file of a release, `$pkgver` still in them
    tag: String,
    file: String,
}

/// A release that was looked at and taken.
#[derive(Debug, Clone, PartialEq)]
pub struct Taken {
    pub version: String,
    pub sha256: String,
}

/// A release that may be taken, before its file was looked at.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub version: String,
    pub tag: String,
    pub file: String,
    /// the checksum GitHub lists for the file, if it does
    pub listed: Option<String>,
}

fn line_value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let v = text.lines().find_map(|l| l.strip_prefix(key))?;
    Some(v.split(" #").next().unwrap_or(v).trim().trim_matches(['"', '\'']))
}

/// Whether the recipe takes releases by itself (the pins leave it out: src/pins.rs).
pub fn takes(text: &str) -> bool {
    line_value(text, "_takes_releases_after=").is_some()
}

/// A version that may be written into a recipe. The recipe is a shell script and the version comes from the internet: numbers
/// and dots only.
fn plain_version(v: &str) -> bool {
    v.len() <= 24 && !v.is_empty() && v.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

fn checksum(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// What the recipe says about it: None for a recipe that does not take releases by itself, an error for one that says it but
/// not everything that is needed.
pub fn taker_of(name: &str, text: &str) -> R<Option<Taker>> {
    let Some(days) = line_value(text, "_takes_releases_after=") else { return Ok(None) };
    let bad = |what: &str| format!("error: the recipe {name} takes releases by itself, but {what}");
    let days = days.parse::<u64>().ok().filter(|d| (1..=60).contains(d)).ok_or_else(|| bad("_takes_releases_after is not 1 to 60 days"))?;
    let workflow = line_value(text, "_built_by=").unwrap_or_default();
    if !workflow.starts_with(".github/workflows/") || workflow.contains(char::is_whitespace) {
        return Err(bad("_built_by names no workflow of the project"));
    }
    let pinned = line_value(text, "pkgver=").filter(|v| plain_version(v)).ok_or_else(|| bad("its pkgver is not numbers and dots"))?;
    let start = "https://github.com/";
    let source = text
        .match_indices(start)
        .map(|(i, _)| &text[i + start.len()..])
        .map(|rest| rest.split(['"', '\'', ')', '\n']).next().unwrap_or_default().replace("${pkgver}", "$pkgver"))
        .find(|u| u.split('/').count() == 6 && u.split('/').skip(2).take(2).eq(["releases", "download"]))
        .ok_or_else(|| bad("no source is a file of a GitHub release"))?;
    let part: Vec<&str> = source.split('/').collect();
    if text.lines().filter(|l| l.starts_with("sha256sums=(")).count() != 1 || sums_of(text).len() != 1 {
        return Err(bad("it does not have exactly one sha256 checksum"));
    }
    Ok(Some(Taker {
        repo: format!("{}/{}", part[0], part[1]),
        pinned: pinned.to_string(),
        days,
        workflow: workflow.to_string(),
        tag: part[4].to_string(),
        file: part[5].to_string(),
    }))
}

/// The checksums in the recipe.
fn sums_of(text: &str) -> Vec<&str> {
    let Some(at) = text.find("\nsha256sums=(") else { return Vec::new() };
    let rest = &text[at + 13..];
    rest[..rest.find(')').unwrap_or(rest.len())].split(['"', '\'', ' ', '\n']).filter(|s| !s.is_empty()).collect()
}

/// The recipe with another version and checksum. pkgrel stays: it counts what I changed in the recipe.
pub fn rewritten(text: &str, to: &Taken) -> R<String> {
    if !plain_version(&to.version) || !checksum(&to.sha256) {
        return Err(format!("error: {:?} with the checksum {:?} is not written into a recipe", to.version, to.sha256));
    }
    let old = sums_of(text).first().map(|s| s.to_string()).ok_or("error: the recipe has no sha256 checksum")?;
    let mut out = String::new();
    for l in text.lines() {
        if l.starts_with("pkgver=") {
            out.push_str(&format!("pkgver={}", to.version));
        } else {
            out.push_str(&l.replace(&old, &to.sha256));
        }
        out.push('\n');
    }
    Ok(out)
}

/// `secs` since 1970 as GitHub writes a time ("2026-12-26T06:52:56Z"), so two times compare as text.
pub fn stamp(secs: u64) -> String {
    let (days, s) = (secs / 86400, secs % 86400);
    // the day's date in the calendar of eras of 400 years that begin on 1 March
    let z = days + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + u64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", s / 3600, s / 60 % 60, s % 60)
}

/// The newest final release newer than `than` whose page and file have not changed since `before`. A file that was put there
/// again starts the wait anew.
pub fn candidate(t: &Taker, releases: &str, than: &str, before: &str) -> Option<Candidate> {
    let Ok(Value::Array(all)) = serde_json::from_str::<Value>(releases) else { return None };
    let flag = |r: &Value, k: &str| r.get(k).and_then(Value::as_bool).unwrap_or(false);
    let text = |r: &Value, k: &str| r.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
    let old = |when: String| when.len() == before.len() && when.as_str() <= before;
    all.iter()
        .filter(|r| !flag(r, "draft") && !flag(r, "prerelease") && old(text(r, "published_at")))
        .filter_map(|r| {
            let tag = text(r, "tag_name");
            let version = tag.strip_prefix('v').unwrap_or(&tag).to_string();
            if !plain_version(&version) || compare(&version, than) != Ordering::Greater || t.tag.replace("$pkgver", &version) != tag {
                return None;
            }
            let file = t.file.replace("$pkgver", &version);
            let asset = r.get("assets")?.as_array()?.iter().find(|a| text(a, "name") == file && old(text(a, "updated_at")))?;
            let listed = asset.get("digest").and_then(Value::as_str).and_then(|d| d.strip_prefix("sha256:")).map(str::to_string);
            Some(Candidate { version, tag, file, listed })
        })
        .max_by(|a, b| compare(&a.version, &b.version))
}

/// What the publish asks of the world; the tests have a stand-in.
pub trait World {
    fn releases(&self, repo: &str) -> R<String>;
    /// Downloads the release's file.
    fn download(&self, t: &Taker, c: &Candidate, to: &Path) -> R<()>;
    /// Whether GitHub's build record proves where the file comes from; an error says why not.
    fn proven(&self, t: &Taker, c: &Candidate, file: &Path) -> R<()>;
}

pub struct GitHub;

impl World for GitHub {
    fn releases(&self, repo: &str) -> R<String> {
        ask_github(repo)
    }

    fn download(&self, t: &Taker, c: &Candidate, to: &Path) -> R<()> {
        let url = format!("https://github.com/{}/releases/download/{}/{}", t.repo, c.tag, c.file);
        Cmd::new(["curl", "-fsSL", "--proto", "=https", "--proto-redir", "=https", "--max-time", "900", "--max-filesize", LARGEST, "-o"])
            .arg(to)
            .args(["--", &url])
            .quiet()
    }

    fn proven(&self, t: &Taker, c: &Candidate, file: &Path) -> R<()> {
        Cmd::new(["gh", "attestation", "verify"])
            .arg(file)
            .args(["--repo", &t.repo, "--source-ref", &format!("refs/tags/{}", c.tag)])
            .args(["--signer-workflow", &format!("{}/{}", t.repo, t.workflow), "--deny-self-hosted-runners"])
            .said()?
            .map(|_| ())
    }
}

fn sha256_of(p: &Path) -> R<String> {
    let io = |e: std::io::Error| format!("error: cannot read {}: {e}", p.display());
    let mut f = fs::File::open(p).map_err(io)?;
    let (mut h, mut buf) = (Sha256::new(), vec![0u8; 1 << 16]);
    loop {
        let n = f.read(&mut buf).map_err(io)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Downloads a candidate and looks at it. The outer error is one that may pass (no answer, a broken download), the inner one
/// says why the file is refused.
fn look(world: &dyn World, t: &Taker, c: &Candidate, at: &Path) -> R<Result<Taken, String>> {
    let _ = fs::remove_file(at);
    world.download(t, c, at)?;
    let sha256 = sha256_of(at)?;
    let said = if c.listed.as_ref().is_some_and(|l| *l != sha256) {
        Err("its checksum is not the one GitHub lists".to_string())
    } else {
        world.proven(t, c, at)
    };
    let _ = fs::remove_file(at);
    // (no answer is not a no: asked again at the next publish)
    if let Err(why) = &said {
        if passing(why) {
            return Err(why.clone());
        }
    }
    Ok(said.map(|()| Taken { version: c.version.clone(), sha256 }))
}

/// What was taken and what was refused, for each recipe (`taken.json` in the publish's folder).
fn load(state: &Path) -> Map<String, Value> {
    fs::read_to_string(state).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save(state: &Path, all: &Map<String, Value>) -> R<()> {
    let text = serde_json::to_string_pretty(all).unwrap_or_default() + "\n";
    let new = state.with_extension("json.new");
    fs::write(&new, text).and_then(|()| fs::rename(&new, state)).map_err(|e| format!("error: cannot write {}: {e}", state.display()))
}

fn taken_before(all: &Map<String, Value>, name: &str) -> Option<Taken> {
    let e = all.get(name)?;
    let get = |k: &str| e.get(k).and_then(Value::as_str).map(str::to_string);
    let t = Taken { version: get("version")?, sha256: get("sha256")? };
    (plain_version(&t.version) && checksum(&t.sha256)).then_some(t)
}

/// A copy of the recipe's folder with the taken version in it.
fn copy_with(from: &Path, to: &Path, text: &str) -> R<()> {
    let io = |p: &Path, e: std::io::Error| format!("error: {}: {e}", p.display());
    match fs::remove_dir_all(to) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(io(to, e)),
        _ => fs::create_dir_all(to).map_err(|e| io(to, e))?,
    }
    for e in fs::read_dir(from).map_err(|e| io(from, e))? {
        let e = e.map_err(|e| io(from, e))?;
        // (its files only: folders are what makepkg left there)
        if e.path().is_file() && !e.file_name().to_string_lossy().ends_with(".pkg.tar.zst") {
            fs::copy(e.path(), to.join(e.file_name())).map_err(|x| io(&e.path(), x))?;
        }
    }
    fs::write(to.join("PKGBUILD"), text).map_err(|e| io(to, e))
}

/// Gives each recipe that takes releases by itself its newest proven version: the recipe's folder becomes a copy in
/// `work`/taken. `now` is the time in seconds since 1970. A recipe that cannot be brought further stays at the version it has,
/// and never keeps the others from being built. Returns the lines to say; `notify` gets title and text of what a person should
/// know: a refused release, once.
pub fn take_all(recipes: &mut [Recipe], work: &Path, now: u64, world: &dyn World, notify: &mut dyn FnMut(&str, &str)) -> Vec<String> {
    let mut said = Vec::new();
    for r in recipes {
        let Ok(text) = fs::read_to_string(r.dir.join("PKGBUILD")) else { continue };
        match taker_of(&r.name, &text) {
            Ok(None) => {}
            Ok(Some(t)) => match take(r, &t, &text, work, now, world, &mut said, notify) {
                Ok(()) => {}
                Err(e) => said.push(format!("{}: no newer release taken: {}", r.name, e.trim_start_matches("error: "))),
            },
            Err(e) => said.push(e.trim_start_matches("error: ").to_string()),
        }
    }
    said
}

#[allow(clippy::too_many_arguments)]
fn take(
    r: &mut Recipe,
    t: &Taker,
    text: &str,
    work: &Path,
    now: u64,
    world: &dyn World,
    said: &mut Vec<String>,
    notify: &mut dyn FnMut(&str, &str),
) -> R<()> {
    let (state, dir) = (work.join("taken.json"), work.join("taken"));
    fs::create_dir_all(&dir).map_err(|e| format!("error: cannot make {}: {e}", dir.display()))?;
    let mut all = load(&state);
    let mut have = taken_before(&all, &r.name).filter(|b| compare(&b.version, &t.pinned) == Ordering::Greater);
    // what was taken before is built whatever happens now: without it the package would go back to the recipe's own version
    let mut problem = None;
    let than = have.as_ref().map_or(t.pinned.clone(), |b| b.version.clone());
    let found = world.releases(&t.repo).map(|list| candidate(t, &list, &than, &stamp(now.saturating_sub(t.days * 86400))));
    match found {
        Ok(None) => {}
        Err(e) => problem = Some(e),
        Ok(Some(c)) => match look(world, t, &c, &dir.join(format!("{}.download", r.name))) {
            Err(e) => problem = Some(e),
            Ok(Ok(new)) => {
                let mut e = Map::new();
                e.insert("version".into(), new.version.clone().into());
                e.insert("sha256".into(), new.sha256.clone().into());
                all.insert(r.name.clone(), Value::Object(e));
                save(&state, &all)?;
                said.push(format!("{}: takes the release {} (it had {than})", r.name, new.version));
                have = Some(new);
            }
            Ok(Err(why)) => {
                let why = why.lines().next().unwrap_or_default().trim_start_matches("error: ").to_string();
                said.push(format!("{}: the release {} is refused, {than} stays: {why}", r.name, c.version));
                let told = all.get(&r.name).and_then(|e| e.get("refused")).and_then(Value::as_str) == Some(c.version.as_str());
                if !told {
                    notify(
                        &format!("Labyrinth packages: {} {} is refused", r.name, c.version),
                        &format!("GitHub's build record does not prove where this release comes from, so {than} stays.\n{why}"),
                    );
                    let e = all.entry(r.name.clone()).or_insert_with(|| Value::Object(Map::new()));
                    if let Value::Object(e) = e {
                        e.insert("refused".into(), c.version.clone().into());
                    }
                    save(&state, &all)?;
                }
            }
        },
    }
    if let Some(h) = &have {
        let copy: PathBuf = dir.join(&r.name);
        copy_with(&r.dir, &copy, &rewritten(text, h)?)?;
        r.dir = copy;
    }
    problem.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const HEX: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    /// 2026-12-30 12:00:00 UTC
    const NOW: u64 = 1_798_632_000;

    fn recipe() -> String {
        format!(
            "# a comment about pkgver=9\npkgname=app\npkgver=2.9.0\npkgrel=2\n_takes_releases_after=3 # days\n_built_by=.github/workflows/release.yml\n\
             url='https://github.com/example/app'\nsource=(\"$pkgname-$pkgver.tar.gz::https://github.com/example/app/releases/download/v$pkgver/app.tar.gz\")\n\
             sha256sums=('{HEX}')\n"
        )
    }

    fn release(v: &str, published: &str, updated: &str, digest: &str) -> Value {
        serde_json::json!({"tag_name": format!("v{v}"), "draft": false, "prerelease": false, "published_at": published,
            "assets": [{"name": "app.tar.gz", "updated_at": updated, "digest": digest}, {"name": "other", "updated_at": updated}]})
    }

    fn list(l: &[(&str, &str)]) -> String {
        Value::Array(l.iter().map(|(v, d)| release(v, d, d, "")).collect()).to_string()
    }

    fn taker() -> Taker {
        taker_of("app", &recipe()).unwrap().unwrap()
    }

    #[test]
    fn times_are_written_as_github_writes_them() {
        for (s, t) in [
            (0, "1970-01-01T00:00:00Z"),
            (951_782_400, "2000-02-29T00:00:00Z"),
            (NOW, "2026-12-30T12:00:00Z"),
            (1_735_689_599, "2024-12-31T23:59:59Z"),
        ] {
            assert_eq!(stamp(s), t);
        }
    }

    #[test]
    fn a_recipe_says_what_it_takes() {
        let t = taker();
        assert_eq!((t.repo.as_str(), t.pinned.as_str(), t.days), ("example/app", "2.9.0", 3));
        assert_eq!((t.tag.as_str(), t.file.as_str(), t.workflow.as_str()), ("v$pkgver", "app.tar.gz", ".github/workflows/release.yml"));
        assert_eq!(taker_of("x", "pkgver=1\nsource=(\"https://github.com/a/b/releases/download/v1/f\")\n"), Ok(None), "a pin");
        for (from, to) in [
            ("_after=3", "_after=0"),
            ("_built_by=.github/workflows/release.yml", ""),
            ("pkgver=2.9.0", "pkgver=2.9.0rc1"),
            ("releases/download", "archive/refs"),
            ("sha256sums=(", "b2sums=("),
        ] {
            assert!(taker_of("app", &recipe().replace(from, to)).is_err(), "{from} -> {to}");
        }
        let two = recipe().replace(&format!("('{HEX}')"), &format!("('{HEX}'\n '{HEX}')"));
        assert!(taker_of("app", &two).is_err(), "which of two checksums is not guessed");
    }

    #[test]
    fn the_copy_has_the_new_version_and_checksum_and_nothing_else_changed() {
        let to = Taken { version: "2.9.2".into(), sha256: "b".repeat(64) };
        let new = rewritten(&recipe(), &to).unwrap();
        assert_eq!(new, recipe().replace("pkgver=2.9.0", "pkgver=2.9.2").replace(HEX, &to.sha256));
        for (v, s) in [("2.9.2;id", "b".repeat(64)), ("$(id)", "b".repeat(64)), ("", "b".repeat(64)), ("2.9.2", "b'".repeat(32))] {
            assert!(rewritten(&recipe(), &Taken { version: v.into(), sha256: s }).is_err(), "{v}");
        }
    }

    #[test]
    fn the_newest_release_that_is_old_enough_is_the_candidate() {
        let t = taker();
        let before = stamp(NOW - 3 * 86400);
        let all = list(&[
            ("2.9.3", "2026-12-29T10:42:20Z"),
            ("2.9.2", "2026-12-27T12:00:01Z"),
            ("2.9.1", "2026-12-27T12:00:00Z"),
            ("2.10.0", "2026-12-26T00:00:00Z"),
            ("2.8.2", "2026-12-25T05:58:16Z"),
        ]);
        let of = |json: &str, than: &str| candidate(&t, json, than, &before).map(|c| c.version);
        assert_eq!(of(&all, "2.9.0").as_deref(), Some("2.10.0"), "by number");
        assert_eq!(of(&all, "2.10.0"), None, "never back");
        let near = list(&[("2.9.2", "2026-12-27T12:00:01Z"), ("2.9.1", "2026-12-27T12:00:00Z")]);
        assert_eq!(of(&near, "2.9.0").as_deref(), Some("2.9.1"), "three days to the second");
        let again = Value::Array(vec![release("2.9.1", "2026-12-20T00:00:00Z", "2026-12-29T00:00:00Z", "")]).to_string();
        assert_eq!(of(&again, "2.9.0"), None, "a file put there again waits again");
        for (k, v) in [
            ("draft", Value::Bool(true)),
            ("prerelease", Value::Bool(true)),
            ("tag_name", "v2.9.1$(id)".into()),
            ("tag_name", "2.9.1".into()),
        ] {
            let mut r = release("2.9.1", "2026-12-20T00:00:00Z", "2026-12-20T00:00:00Z", "");
            r[k] = v;
            assert_eq!(of(&Value::Array(vec![r]).to_string(), "2.9.0"), None, "{k}");
        }
        assert_eq!(of("{\"message\": \"rate limited\"}", "2.9.0"), None);
    }

    /// A project with a list of releases; `bad` is why its build record does not hold.
    struct Fake {
        list: RefCell<R<String>>,
        bad: RefCell<Option<String>>,
        downloads: RefCell<Vec<String>>,
    }

    impl World for Fake {
        fn releases(&self, repo: &str) -> R<String> {
            assert_eq!(repo, "example/app");
            self.list.borrow().clone()
        }
        fn download(&self, _: &Taker, c: &Candidate, to: &Path) -> R<()> {
            self.downloads.borrow_mut().push(c.version.clone());
            fs::write(to, &c.version).map_err(|e| e.to_string())
        }
        fn proven(&self, _: &Taker, c: &Candidate, file: &Path) -> R<()> {
            assert_eq!(fs::read_to_string(file).unwrap(), c.version, "the file that was downloaded");
            self.bad.borrow().clone().map_or(Ok(()), Err)
        }
    }

    struct Place {
        dir: PathBuf,
        world: Fake,
        told: Vec<String>,
    }

    impl Place {
        fn new(tag: &str, releases: String) -> Place {
            let dir = std::env::temp_dir().join(format!("publish-taken-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            for (name, text) in [("app", recipe()), ("plain", "pkgname=plain\npkgver=1\n".to_string())] {
                fs::create_dir_all(dir.join("lab").join(name).join("src")).unwrap();
                fs::write(dir.join("lab").join(name).join("PKGBUILD"), text).unwrap();
                fs::write(dir.join("lab").join(name).join("app.install"), "x").unwrap();
            }
            fs::create_dir_all(dir.join("work")).unwrap();
            let world = Fake { list: RefCell::new(Ok(releases)), bad: RefCell::new(None), downloads: RefCell::default() };
            Place { dir, world, told: Vec::new() }
        }

        /// One publish: the version of app's recipe that would be built, and what was said.
        fn publish(&mut self) -> (String, Vec<String>) {
            let mut all: Vec<Recipe> = ["app", "plain"]
                .map(|n| Recipe { name: n.into(), dir: self.dir.join("lab").join(n), checkout: self.dir.join("lab"), out: None })
                .into();
            let told = &mut self.told;
            let said = take_all(&mut all, &self.dir.join("work"), NOW, &self.world, &mut |t, b| told.push(format!("{t}: {b}")));
            assert_eq!(all[1].dir, self.dir.join("lab/plain"), "a recipe without the line is left alone");
            assert_eq!(fs::read_to_string(self.dir.join("lab/app/PKGBUILD")).unwrap(), recipe(), "the checkout is not changed");
            assert!(all[0].dir.join("app.install").is_file(), "the recipe's other files are there");
            let text = fs::read_to_string(all[0].dir.join("PKGBUILD")).unwrap();
            (line_value(&text, "pkgver=").unwrap().to_string(), said)
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    const OLD: &str = "2026-12-20T00:00:00Z";

    #[test]
    fn a_proven_release_is_taken_once_and_stays() {
        let mut p = Place::new("proven", list(&[("2.9.1", OLD)]));
        assert_eq!(p.publish(), ("2.9.1".into(), vec!["app: takes the release 2.9.1 (it had 2.9.0)".into()]));
        assert_eq!(p.publish(), ("2.9.1".into(), vec![]), "the next day: the same version, nothing downloaded again");
        assert_eq!(*p.world.downloads.borrow(), ["2.9.1"]);
        *p.world.list.borrow_mut() = Err("error: curl: could not resolve host".into());
        let (v, said) = p.publish();
        assert_eq!(v, "2.9.1", "without an answer it does not go back to the recipe's own version");
        assert!(said[0].contains("no newer release taken"), "{said:?}");
        *p.world.list.borrow_mut() = Ok(list(&[("2.9.2", OLD), ("2.9.1", OLD)]));
        assert_eq!(p.publish().0, "2.9.2");
        // (the stand-in's file holds its version)
        let sum = "3358eb8d594b0d517d5235b1adc3b3b89b756b1fa1a418febf7525b47377a3c1";
        let text = fs::read_to_string(p.dir.join("work/taken/app/PKGBUILD")).unwrap();
        assert!(!text.contains(HEX) && text.contains(sum), "its own checksum: {text}");
        assert!(p.told.is_empty(), "nothing a person has to know");
    }

    #[test]
    fn a_release_that_is_not_proven_is_refused_and_told_once() {
        let mut p = Place::new("refused", list(&[("2.9.1", OLD)]));
        p.publish();
        *p.world.list.borrow_mut() = Ok(list(&[("2.9.2", OLD)]));
        *p.world.bad.borrow_mut() = Some("error: gh attestation verify failed: HTTP 502: Server Error".into());
        assert_eq!(p.publish().0, "2.9.1");
        assert!(p.told.is_empty(), "GitHub had no answer: that is not a refusal");
        *p.world.bad.borrow_mut() = Some("error: gh attestation verify failed: no attestations found".into());
        let (v, said) = p.publish();
        assert_eq!(v, "2.9.1");
        assert!(said[0].contains("2.9.2 is refused, 2.9.1 stays"), "{said:?}");
        assert_eq!(p.publish().0, "2.9.1");
        assert_eq!(p.told.len(), 1, "{:?}", p.told);
        *p.world.bad.borrow_mut() = None;
        assert_eq!(p.publish().0, "2.9.2", "proven later: taken then");
    }

    #[test]
    fn a_file_with_another_checksum_than_github_lists_is_refused() {
        let wrong = Value::Array(vec![release("2.9.1", OLD, OLD, &format!("sha256:{}", "c".repeat(64)))]).to_string();
        let mut p = Place::new("sum", wrong);
        let (v, said) = p.publish();
        assert_eq!(v, "2.9.0", "the recipe's own version");
        assert!(said[0].contains("checksum"), "{said:?}");
        assert!(!p.dir.join("work/taken/app.download").exists(), "the file is not kept");
    }
}
