//! The security bulletins (LAB-257): the pages `security/LSB-*.md` of the Labyrinth_OS repository as one list, `security.json`, in the
//! format of Arch's security tracker, which Heimdall already compares with the installed packages. How a page is written:
//! security/README.md.

use crate::cmd::R;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// The list's name in the release; its signature is beside it.
pub const FILE: &str = "security.json";

/// "2027-001" of "LSB-2027-001.md"; nothing for another file.
fn number(file: &str) -> Option<&str> {
    let n = file.strip_prefix("LSB-")?.strip_suffix(".md")?;
    let (year, count) = n.split_once('-')?;
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    (year.len() == 4 && count.len() == 3 && digits(year) && digits(count)).then_some(n)
}

fn is_day(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    let of = |i: usize, len: usize, most: u32| {
        parts[i].len() == len && parts[i].bytes().all(|b| b.is_ascii_digit()) && (1..=most).contains(&parts[i].parse().unwrap_or(0))
    };
    parts.len() == 3 && of(0, 4, 9999) && of(1, 2, 12) && of(2, 2, 31)
}

/// The entries of one page: one for each version that fixes it, with the packages it is the version of.
fn read(file: &str, text: &str) -> R<Vec<Value>> {
    let no = |what: &str| format!("security/{file}: {what}");
    let name = format!("LSB-{}", number(file).ok_or_else(|| no("its name is not LSB-YEAR-NUMBER.md, as in LSB-2027-001.md"))?);
    let mut lines = text.lines();
    let title = lines.next().and_then(|l| l.strip_prefix("# ")).and_then(|l| l.strip_prefix(&name)).and_then(|l| l.strip_prefix(": "));
    let title = title.map(str::trim).filter(|t| !t.is_empty()).ok_or_else(|| no(&format!("its first line is not \"# {name}: ...\"")))?;
    if title.chars().any(char::is_control) || title.chars().count() > 200 {
        return Err(no("its title has more than 200 characters or one that cannot be shown"));
    }
    // the list right below the title; what comes after it is for people
    let mut said: BTreeMap<&str, &str> = BTreeMap::new();
    for l in lines.skip_while(|l| l.trim().is_empty()).take_while(|l| l.starts_with("- ")) {
        let (key, value) = l[2..].split_once(": ").ok_or_else(|| no(&format!("\"{l}\" is not \"- NAME: VALUE\"")))?;
        if !["Fixed in", "Severity", "Published"].contains(&key) {
            return Err(no(&format!("\"{key}\" is not one of Fixed in, Severity and Published")));
        }
        if said.insert(key, value.trim()).is_some() {
            return Err(no(&format!("\"{key}\" stands there twice")));
        }
    }
    let get = |key: &str| said.get(key).copied().ok_or_else(|| no(&format!("\"- {key}: ...\" is missing below the title")));
    let severity = match get("Severity")? {
        "critical" => "Critical",
        "high" => "High",
        "medium" => "Medium",
        "low" => "Low",
        other => return Err(no(&format!("the severity \"{other}\" is not critical, high, medium or low"))),
    };
    let published = get("Published")?;
    if !is_day(published) {
        return Err(no(&format!("\"{published}\" is not a day as in 2027-01-12")));
    }
    let mut fixed: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for one in get("Fixed in")?.split(',').map(str::trim) {
        let good = one.split_once(' ').filter(|(package, version)| {
            // pacman's names and versions; a version without its release would match no build of ours exactly
            let chars = |s: &str, more: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || more.contains(c));
            chars(package, "-_.+@") && !package.starts_with('-') && chars(version, "-_.+:~") && version.contains('-')
        });
        let (package, version) =
            good.ok_or_else(|| no(&format!("\"{one}\" is not a package with its version, as in heimdall-git 1.1.0-251")))?;
        if fixed.values().flatten().any(|p| *p == package) {
            return Err(no(&format!("{package} stands there twice")));
        }
        fixed.entry(version).or_default().push(package);
    }
    let entry = |(version, packages): (&&str, &Vec<&str>)| {
        json!({
            "name": name, "packages": packages, "status": "Fixed", "severity": severity, "type": title, "affected": "",
            "fixed": version, "issues": [], "published": published,
        })
    };
    Ok(fixed.iter().map(entry).collect())
}

/// All pages of FOLDER as the list's text, the newest first. A folder that is not there has no bulletins.
pub fn list(folder: &Path) -> R<String> {
    let mut pages = BTreeMap::new();
    let files = match fs::read_dir(folder) {
        Ok(files) => files,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok("[]\n".into()),
        Err(e) => return Err(format!("{}: {e}", folder.display())),
    };
    for f in files {
        let f = f.map_err(|e| format!("{}: {e}", folder.display()))?;
        let name = f.file_name().to_string_lossy().into_owned();
        if name == "README.md" {
            continue;
        }
        let text = fs::read_to_string(f.path()).map_err(|e| format!("security/{name}: {e}"))?;
        pages.insert(name.clone(), read(&name, &text)?);
    }
    let all: Vec<Value> = pages.into_values().rev().flatten().collect();
    Ok(format!("{}\n", serde_json::to_string_pretty(&all).map_err(|e| e.to_string())?))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "# LSB-2027-001: Any program could read the notes\n\n- Fixed in: saga-git 1.1.0-7, yggdrasil-minos-git 1.1.0-7, limbo-git 1:1.2-1\n\
        - Severity: medium\n- Published: 2027-01-12\n\nWhat happened: this and that.\n- Severity: none of the program's business\n";

    #[test]
    fn a_page_becomes_an_entry_for_each_version() {
        let e = read("LSB-2027-001.md", PAGE).unwrap();
        assert_eq!(e.len(), 2);
        assert_eq!((&e[0]["packages"], &e[0]["fixed"]), (&json!(["saga-git", "yggdrasil-minos-git"]), &json!("1.1.0-7")));
        assert_eq!((&e[1]["packages"], &e[1]["fixed"]), (&json!(["limbo-git"]), &json!("1:1.2-1")));
        for e in &e {
            assert_eq!((&e["name"], &e["status"], &e["severity"]), (&json!("LSB-2027-001"), &json!("Fixed"), &json!("Medium")));
            assert_eq!((&e["type"], &e["published"]), (&json!("Any program could read the notes"), &json!("2027-01-12")));
        }
    }

    #[test]
    fn a_page_that_is_not_as_it_should_be_is_refused_by_name() {
        let refused = |file: &str, page: &str, why: &str| {
            let e = read(file, page).unwrap_err();
            assert!(e.starts_with(&format!("security/{file}: ")) && e.contains(why), "{e}");
        };
        for file in ["LSB-2027-1.md", "LSB-27-001.md", "lsb-2027-001.md", "LSB-2027-001.txt", "notes.md"] {
            refused(file, PAGE, "its name");
        }
        refused("LSB-2027-002.md", PAGE, "first line");
        for (from, to, why) in [
            ("# LSB-2027-001: Any program could read the notes", "# LSB-2027-001:  ", "first line"),
            ("- Severity: medium\n", "", "\"- Severity: ...\" is missing"),
            ("- Severity: medium\n", "- Severity: bad\n", "\"bad\""),
            ("- Severity: medium\n", "- Severity: low\n- Severity: high\n", "twice"),
            ("- Severity: medium\n", "- Severty: high\n", "\"Severty\""),
            ("2027-01-12", "January 12", "not a day"),
            ("2027-01-12", "2027-13-12", "not a day"),
            ("saga-git 1.1.0-7,", "saga-git,", "\"saga-git\""),
            ("saga-git 1.1.0-7,", "saga-git 1.1.0,", "\"saga-git 1.1.0\""),
            ("saga-git 1.1.0-7,", "--root 1.1.0-7,", "\"--root 1.1.0-7\""),
            ("saga-git 1.1.0-7,", "limbo-git 1.1.0-7,", "limbo-git stands there twice"),
        ] {
            assert!(PAGE.contains(from));
            refused("LSB-2027-001.md", &PAGE.replacen(from, to, 1), why);
        }
    }

    #[test]
    fn the_list_has_the_newest_first_and_one_bad_page_stops_it() {
        let d = std::env::temp_dir().join(format!("lpr-lsb-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        assert_eq!(list(&d).unwrap(), "[]\n");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("README.md"), "How to write one").unwrap();
        assert_eq!(list(&d).unwrap(), "[]\n");
        fs::write(d.join("LSB-2027-001.md"), PAGE).unwrap();
        fs::write(d.join("LSB-2027-002.md"), PAGE.replace("2027-001", "2027-002")).unwrap();
        let all: Vec<Value> = serde_json::from_str(&list(&d).unwrap()).unwrap();
        let names: Vec<&Value> = all.iter().map(|e| &e["name"]).collect();
        assert_eq!(names, ["LSB-2027-002", "LSB-2027-002", "LSB-2027-001", "LSB-2027-001"]);
        fs::write(d.join("LSB-2027-003.md"), PAGE).unwrap();
        assert!(list(&d).unwrap_err().contains("LSB-2027-003.md"));
        fs::remove_dir_all(&d).unwrap();
    }

    /// The real pages: one that cannot be read is found before the publish finds it.
    #[test]
    fn every_bulletin_of_this_repository_is_readable() {
        list(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../security")).unwrap();
    }
}
