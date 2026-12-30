//! Pinned upstream releases (LAB-41): the recipes built from a release on GitHub (a tag's source archive or a release's
//! download: labyrinth-sudo-rs, labyrinth-coreutils-rs, labyrinth-findutils-rs, labyrinth-diffutils-rs, yara-x,
//! disktree, otf-opendyslexic) compared with that project's newest release, so a new one is noticed without anyone looking.
//! A recipe with a line `_follows=PACKAGE` is compared with the version of that package in Arch's core repository instead:
//! labyrinth-boot-stub is built from the systemd release Arch ships, not from systemd's newest.
//! `labyrinth-publish-repo pins` prints the comparison for this checkout (CI runs it weekly; exit code 1 when one is
//! behind); the daily publish asks too and shows a notification once for each new release.
//!
//! The newest release is the newest that is neither a draft nor a pre-release; for a project with only pre-releases (as
//! OpenDyslexic on GitHub) the newest pre-release. GitHub is asked through curl, with GITHUB_TOKEN when it is set; Arch's version is
//! what pacman's package lists said at their last sync.

use crate::cmd::{Cmd, R};
use serde_json::Value;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// A recipe built from a pinned upstream release.
#[derive(Debug, Clone, PartialEq)]
pub struct Pin {
    /// The recipe's folder.
    pub recipe: String,
    /// The project on GitHub, "owner/name".
    pub repo: String,
    /// The recipe's pkgver.
    pub pinned: String,
    /// The package in Arch's core repository whose version it follows (`_follows=`), instead of the project's newest release.
    pub follows: Option<String>,
}

/// The project a recipe's sources pin and its pkgver, when a source is a GitHub tag archive or release download.
pub fn pin_of(recipe: &str, text: &str) -> Option<Pin> {
    let value = |key: &str| text.lines().find_map(|l| l.strip_prefix(key)).map(|v| v.trim().trim_matches(['"', '\'']).to_string());
    let pinned = value("pkgver=")?;
    let follows = value("_follows=");
    let repo = text.match_indices("https://github.com/").find_map(|(i, m)| {
        let mut parts = text[i + m.len()..].split('/');
        let (owner, name) = (parts.next()?, parts.next()?);
        let kind = (parts.next()?, parts.next()?);
        let ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
        (ok(owner) && ok(name) && matches!(kind, ("archive", "refs") | ("releases", "download"))).then(|| format!("{owner}/{name}"))
    })?;
    (!pinned.is_empty()).then(|| Pin { recipe: recipe.to_string(), repo, pinned, follows })
}

/// Every pinned recipe in a folder of recipes (one folder each, its PKGBUILD inside), by folder name. A recipe that takes its
/// project's releases by itself (src/taken.rs) is not one: nobody has to be told.
pub fn pins(recipes: &Path) -> Vec<Pin> {
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(recipes) else { return out };
    let mut dirs: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    dirs.sort();
    for d in dirs {
        let name = d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if let Some(p) = fs::read_to_string(d.join("PKGBUILD")).ok().filter(|t| !crate::taken::takes(t)).and_then(|t| pin_of(&name, &t)) {
            out.push(p);
        }
    }
    out
}

/// Compares two versions part by part: runs of digits as numbers, anything else as text ("0.2.9" < "0.2.15").
pub fn compare(a: &str, b: &str) -> Ordering {
    fn parts(s: &str) -> Vec<(u64, String)> {
        let mut out = Vec::new();
        let mut chars = s.chars().peekable();
        while let Some(&c) = chars.peek() {
            if c.is_ascii_digit() {
                let mut n = String::new();
                while let Some(&d) = chars.peek().filter(|d| d.is_ascii_digit()) {
                    n.push(d);
                    chars.next();
                }
                out.push((n.parse().unwrap_or(u64::MAX), String::new()));
            } else if c.is_ascii_alphabetic() {
                let mut w = String::new();
                while let Some(&d) = chars.peek().filter(|d| d.is_ascii_alphabetic()) {
                    w.push(d);
                    chars.next();
                }
                out.push((0, w));
            } else {
                chars.next();
            }
        }
        out
    }
    let (a, b) = (parts(a), parts(b));
    for i in 0..a.len().max(b.len()) {
        let o = match (a.get(i), b.get(i)) {
            (Some(x), Some(y)) => x.0.cmp(&y.0).then_with(|| x.1.cmp(&y.1)),
            (Some(_), None) => Ordering::Greater,
            (None, Some(_)) => Ordering::Less,
            (None, None) => Ordering::Equal,
        };
        if o != Ordering::Equal {
            return o;
        }
    }
    Ordering::Equal
}

/// The newest release in GitHub's list of releases (the JSON of /repos/OWNER/NAME/releases), its leading "v" taken off.
pub fn newest(releases: &str) -> Option<String> {
    let Ok(Value::Array(all)) = serde_json::from_str::<Value>(releases) else { return None };
    let flag = |r: &Value, k: &str| r.get(k).and_then(Value::as_bool).unwrap_or(false);
    let tags = |final_only: bool| -> Vec<String> {
        all.iter()
            .filter(|r| !flag(r, "draft") && !(final_only && flag(r, "prerelease")))
            .filter_map(|r| r.get("tag_name").and_then(Value::as_str))
            .map(|t| t.strip_prefix('v').unwrap_or(t).to_string())
            .collect()
    };
    let finals = tags(true);
    let list = if finals.is_empty() { tags(false) } else { finals };
    list.into_iter().max_by(|a, b| compare(a, b))
}

/// GitHub's list of a project's releases (curl, 30 s at most). The token goes to curl on its standard input (`-H @-`), never on
/// its command line, which an error message would show.
pub fn ask_github(repo: &str) -> R<String> {
    let token = std::env::var("GITHUB_TOKEN").ok().filter(|t| !t.is_empty());
    let mut c = Cmd::new(["curl", "-fsSL", "--max-time", "30", "-H", "Accept: application/vnd.github+json"]);
    if token.is_some() {
        c = c.args(["-H", "@-"]);
    }
    let c = c.arg(format!("https://api.github.com/repos/{repo}/releases?per_page=30"));
    let header = token.map(|t| format!("Authorization: Bearer {t}\n"));
    let out = c.bytes(Some(header.as_deref().unwrap_or_default().as_bytes()))?;
    String::from_utf8(out).map_err(|_| format!("error: GitHub's answer for {repo} is not UTF-8"))
}

/// The version in what `pacman -Si` prints, without epoch and pkgrel.
pub fn arch_version(info: &str) -> Option<String> {
    let v = info.lines().find_map(|l| l.strip_prefix("Version")?.trim_start().strip_prefix(':'))?.trim();
    let v = v.split_once(':').map_or(v, |(_, v)| v);
    let v = v.rsplit_once('-').map_or(v, |(v, _)| v);
    (!v.is_empty()).then(|| v.to_string())
}

/// The version a pin is compared with: Arch's of the package it follows, else its project's newest release on GitHub.
pub fn ask_newest(p: &Pin) -> R<String> {
    match &p.follows {
        Some(package) => {
            let info = Cmd::new(["pacman", "-Si", "--", &format!("core/{package}")]).env("LC_ALL", "C").text()?;
            arch_version(&info).ok_or_else(|| format!("pacman names no version of core/{package}"))
        }
        None => newest(&ask_github(&p.repo)?).ok_or_else(|| "no release found".to_string()),
    }
}

/// Each pin with the version it is compared with (`ask_newest`), or why it could not be told.
pub fn check(recipes: &Path, ask: &dyn Fn(&Pin) -> R<String>) -> Vec<(Pin, R<String>)> {
    pins(recipes)
        .into_iter()
        .map(|p| {
            let found = ask(&p);
            (p, found)
        })
        .collect()
}

/// `labyrinth-publish-repo pins`: the comparison printed; 0 every pin is the newest, 1 one or more are behind, 2 GitHub or
/// pacman gave no answer for one.
pub fn report(recipes: &Path, ask: &dyn Fn(&Pin) -> R<String>) -> i32 {
    let mut code = 0;
    for (p, found) in check(recipes, ask) {
        let what = p.follows.as_ref().map_or_else(|| p.repo.clone(), |f| format!("{} (Arch's {f})", p.recipe));
        match found {
            Ok(n) if compare(&n, &p.pinned) == Ordering::Greater => {
                println!(
                    "BEHIND  {what}: pinned {}, newest release {n} (packages/pkgbuilds/{}/PKGBUILD: pkgver, the checksum, pkgrel back to 1)",
                    p.pinned, p.recipe
                );
                code = code.max(1);
            }
            Ok(_) => println!("ok      {what} {} is the newest release", p.pinned),
            Err(e) => {
                println!("FAIL    {what}: {}", e.lines().next().unwrap_or("no answer"));
                code = 2;
            }
        }
    }
    code
}

/// The daily publish's part: a notification for each newer release not told before (`told` keeps the last one told for each
/// project). A project GitHub did not answer for is left for the next day. Returns what was told.
pub fn tell_new(recipes: &Path, told: &Path, ask: &dyn Fn(&Pin) -> R<String>, notify: &mut dyn FnMut(&str, &str)) -> Vec<String> {
    let mut before: BTreeMap<String, String> =
        fs::read_to_string(told).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let mut lines = Vec::new();
    for (p, found) in check(recipes, ask) {
        let Ok(n) = found else { continue };
        if compare(&n, &p.pinned) == Ordering::Greater && before.get(&p.repo) != Some(&n) {
            lines.push(format!("{}: {n} is out (the recipe has {})", p.recipe, p.pinned));
            before.insert(p.repo, n);
        }
    }
    if !lines.is_empty() {
        notify("Labyrinth packages: a newer upstream release", &lines.join("\n"));
        if let Ok(text) = serde_json::to_string_pretty(&before) {
            let _ = fs::write(told, text + "\n");
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn releases(list: &[(&str, bool, bool)]) -> String {
        let items: Vec<Value> =
            list.iter().map(|(t, pre, draft)| serde_json::json!({"tag_name": t, "prerelease": pre, "draft": draft})).collect();
        Value::Array(items).to_string()
    }

    #[test]
    fn a_recipe_names_its_project_and_pin() {
        let sudo = "pkgver=0.2.15\nsource=(\"sudo-rs-$pkgver.tar.gz::https://github.com/example-org/sudo-rs/archive/refs/tags/v$pkgver.tar.gz\")\n";
        assert_eq!(
            pin_of("labyrinth-sudo-rs", sudo),
            Some(Pin { recipe: "labyrinth-sudo-rs".into(), repo: "example-org/sudo-rs".into(), pinned: "0.2.15".into(), follows: None })
        );
        let font = "url='https://github.com/example/font'\npkgver=0.91.12\nsource=(\"https://github.com/example/font/releases/download/v$pkgver/f.zip\")\n";
        assert_eq!(pin_of("otf-font", font).map(|p| p.repo), Some("example/font".into()), "the source, not the url line");
        let stub = "pkgver=262.3\n_follows=systemd\nsource=(\"https://github.com/example/systemd/archive/refs/tags/v$pkgver.tar.gz\")\n";
        assert_eq!(pin_of("stub", stub).and_then(|p| p.follows).as_deref(), Some("systemd"));
        let own = "pkgver=1.0.0\nsource=(\"git+https://github.com/example/own.git\")\n";
        assert_eq!(pin_of("own", own), None, "a git source follows a branch: nothing pinned");
    }

    #[test]
    fn versions_compare_by_number() {
        assert_eq!(compare("0.2.15", "0.2.9"), Ordering::Greater);
        assert_eq!(compare("1.25.0", "1.23.0"), Ordering::Greater);
        assert_eq!(compare("1.0", "1.0.0"), Ordering::Less);
        assert_eq!(compare("2.0.0", "2.0.0"), Ordering::Equal);
    }

    #[test]
    fn the_newest_release_is_final_unless_there_are_only_previews() {
        let list = releases(&[("v1.26.0-rc1", true, false), ("v1.27.0", false, true), ("v1.25.0", false, false), ("v1.9.0", false, false)]);
        assert_eq!(newest(&list).as_deref(), Some("1.25.0"), "no pre-release, no draft, by number");
        let previews = releases(&[("v0.91.2", true, false), ("v0.91.12", true, false)]);
        assert_eq!(newest(&previews).as_deref(), Some("0.91.12"));
        assert_eq!(newest("[]"), None);
        assert_eq!(newest("{\"message\": \"rate limited\"}"), None);
    }

    #[test]
    fn arch_s_version_is_read_from_pacman() {
        let info = "Repository      : core\nName            : systemd\nVersion         : 262.3-1\nDescription     : Version : 9-9\n";
        assert_eq!(arch_version(info).as_deref(), Some("262.3"));
        assert_eq!(arch_version("Version         : 1:9.11-2\n").as_deref(), Some("9.11"), "no epoch");
        assert_eq!(arch_version("error: package 'core/x' was not found\n"), None);
    }

    fn recipes(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("publish-pins-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for (r, v, repo) in [("tool-a", "1.0.0", "example/a"), ("tool-b", "2.0.0", "example/b")] {
            fs::create_dir_all(dir.join(r)).unwrap();
            let text = format!("pkgver={v}\nsource=(\"https://github.com/{repo}/archive/refs/tags/v$pkgver.tar.gz\")\n");
            fs::write(dir.join(r).join("PKGBUILD"), text).unwrap();
        }
        fs::create_dir_all(dir.join("own")).unwrap();
        fs::write(dir.join("own/PKGBUILD"), "pkgver=1\nsource=(\"git+https://github.com/example/own.git\")\n").unwrap();
        dir
    }

    #[test]
    fn the_report_says_which_pin_is_behind() {
        let dir = recipes("report");
        let ask = |p: &Pin| -> R<String> { Ok(if p.repo == "example/a" { "1.1.0" } else { "2.0.0" }.to_string()) };
        assert_eq!(report(&dir, &ask), 1);
        let none_behind = |_: &Pin| -> R<String> { Ok("1.0.0".into()) };
        assert_eq!(report(&dir, &none_behind), 0, "an older newest release is no news");
        let offline = |_: &Pin| -> R<String> { Err("curl: (6) could not resolve host".into()) };
        assert_eq!(report(&dir, &offline), 2);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_new_release_is_told_once() {
        let dir = recipes("tell");
        let told = dir.join("pins-told.json");
        let newest_a = std::cell::RefCell::new("1.1.0");
        let ask = |p: &Pin| -> R<String> {
            match p.repo.as_str() {
                "example/a" => Ok(newest_a.borrow().to_string()),
                _ => Err("GitHub did not answer".into()),
            }
        };
        let mut shown = Vec::new();
        let mut notify = |t: &str, b: &str| shown.push(format!("{t}: {b}"));
        assert_eq!(tell_new(&dir, &told, &ask, &mut notify), ["tool-a: 1.1.0 is out (the recipe has 1.0.0)"]);
        assert_eq!(tell_new(&dir, &told, &ask, &mut notify), Vec::<String>::new(), "the same release is not told again");
        *newest_a.borrow_mut() = "1.2.0";
        assert_eq!(tell_new(&dir, &told, &ask, &mut notify), ["tool-a: 1.2.0 is out (the recipe has 1.0.0)"]);
        assert_eq!(shown.len(), 2, "{shown:?}");
        fs::remove_dir_all(&dir).unwrap();
    }
}
