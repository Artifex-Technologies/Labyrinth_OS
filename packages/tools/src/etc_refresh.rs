//! labyrinth-etc-refresh: brings an installed system the files in /etc that our image writes over another package's (LAB-198).
//!
//! profile/not-packaged.txt lists them: pacman keeps such a file as a changed configuration file, so neither its package nor
//! one of ours ever replaces it. The login screen of a system installed from 1.0.0 kept typing US on a German keyboard, though
//! the update had brought the program that mends it (YGG-493). So: a file that is still byte for byte what one of our images
//! wrote becomes today's. One that anybody changed is theirs and stays, with no word about it.
//!
//! Run by a pacman hook (labyrinth-etc-refresh.hook) after the transaction, not by this package's scriptlet: today's file may need
//! programs which the same update brings later (`needs`). pacman reads its hooks again after the packages have changed, so this
//! works in the very update that brings it. Nothing is restarted; the login screen reads its file when it next starts. It always
//! exits 0: pacman could not do anything about an error.
//!
//! When the image's file changes: the sum of its last released text joins `shipped` (a test here says so).

use sha2::{Digest, Sha256};
use std::io::{self, Read};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

struct File {
    path: &'static str,
    /// SHA-256 of what our released images wrote there before
    shipped: &'static [&'static str],
    /// what the image writes today
    new: &'static str,
    /// what has to be there for `new` to work
    needs: &'static [&'static str],
}

const FILES: &[File] = &[File {
    path: "/etc/greetd/config.toml",
    // 1.0.0 and 1.1.0
    shipped: &["332266a13c96f5337ae7af5d5d3fe3fb55a6f9018e54c062cbf048bb4392a28d"],
    new: include_str!("../../../profile/airootfs/etc/greetd/config.toml"),
    needs: &["/usr/lib/yggdrasil/greeter-cage", "/etc/pam.d/greetd-greeter"],
}];

fn sum(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// F under ROOT ("" for the system) brought up to date: whether it was. A link is not followed.
fn refresh(root: &str, f: &File) -> io::Result<bool> {
    let path = format!("{root}{}", f.path);
    let mut open = match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound || e.raw_os_error() == Some(libc::ELOOP) => return Ok(false),
        open => open?,
    };
    let mut text = vec![];
    open.read_to_end(&mut text)?;
    if !f.shipped.contains(&sum(&text).as_str()) || !f.needs.iter().all(|n| crate::sh::exists(&format!("{root}{n}"))) {
        return Ok(false);
    }
    let was = open.metadata()?;
    crate::sh::replace_file(&path, f.new.as_bytes(), was.mode() & 0o7777, Some((was.uid(), was.gid())))?;
    Ok(true)
}

pub fn main() -> i32 {
    for f in FILES {
        match refresh("", f) {
            Ok(true) => println!("{} brought up to date (nobody had changed it)", f.path),
            Ok(false) => {}
            Err(e) => eprintln!("labyrinth-etc-refresh: {}: {e}", f.path),
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    /// What 1.0.0 and 1.1.0 wrote.
    const OLD: &str = include_str!("text/greetd-config-1.0.0.toml");

    /// A system with greetd's file saying TEXT, and NEEDS there; what `refresh` gave and what the file says then.
    fn after(text: &str, needs: &[&str]) -> (bool, String) {
        let d = TempDir::new();
        for n in needs.iter().chain([&FILES[0].path]) {
            fs::create_dir_all(d.p(n[1..].rsplit_once('/').unwrap().0)).unwrap();
            fs::write(d.p(&n[1..]), "").unwrap();
        }
        let path = d.p(&FILES[0].path[1..]);
        fs::write(&path, text).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        let done = refresh(d.p("").trim_end_matches('/'), &FILES[0]).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o7777, 0o640);
        (done, fs::read_to_string(&path).unwrap())
    }

    #[test]
    fn the_login_screens_file_of_the_released_images_becomes_todays() {
        let (done, text) = after(OLD, FILES[0].needs);
        assert!(done);
        assert_eq!(text, FILES[0].new);
        // it needs what it names
        let service = text.split("service = \"").nth(1).unwrap().split('"').next().unwrap();
        assert!(text.contains(FILES[0].needs[0]) && FILES[0].needs[1] == format!("/etc/pam.d/{service}"));
        assert_eq!(after(FILES[0].new, FILES[0].needs), (false, FILES[0].new.into()), "once");
    }

    #[test]
    fn a_file_somebody_changed_stays() {
        let theirs = OLD.replace("vt = 7", "vt = 1");
        assert_eq!(after(&theirs, FILES[0].needs), (false, theirs));
    }

    #[test]
    fn it_waits_for_the_programs_todays_file_starts() {
        for missing in 0..FILES[0].needs.len() {
            let mut needs = FILES[0].needs.to_vec();
            needs.remove(missing);
            assert_eq!(after(OLD, &needs), (false, OLD.into()));
        }
    }

    #[test]
    fn a_missing_file_and_a_link_are_left_alone() {
        let d = TempDir::new();
        let root = d.p("").trim_end_matches('/').to_string();
        assert!(!refresh(&root, &FILES[0]).unwrap());
        for n in FILES[0].needs.iter().chain([&FILES[0].path]) {
            fs::create_dir_all(d.p(n[1..].rsplit_once('/').unwrap().0)).unwrap();
            fs::write(d.p(&n[1..]), OLD).unwrap();
        }
        let path = d.p(&FILES[0].path[1..]);
        fs::rename(&path, d.p("elsewhere")).unwrap();
        std::os::unix::fs::symlink(d.p("elsewhere"), &path).unwrap();
        assert!(!refresh(&root, &FILES[0]).unwrap());
        assert_eq!(fs::read_to_string(d.p("elsewhere")).unwrap(), OLD);
    }

    /// The sums of the texts in the image today. After a change there: a sum that a released image wrote (docs/VERSIONING.md)
    /// moves to `shipped`, and the new one comes here.
    #[test]
    fn a_changed_file_of_the_image_is_noticed() {
        let now: Vec<String> = FILES.iter().map(|f| sum(f.new.as_bytes())).collect();
        assert_eq!(now, ["cf7cdf9e3fc3f346bd4a6ece7bce3c808c961f7a9f6106adf24d04dadc94481f"], "read this test's comment");
        assert!(FILES.iter().zip(&now).all(|(f, now)| !f.shipped.contains(&now.as_str())));
    }

    /// The hook runs after the packages that bring this program and what the files need, and only files the image writes over
    /// another package's are here.
    #[test]
    fn the_hook_and_the_list_of_files_fit() {
        let repo = |f: &str| fs::read_to_string(format!("{}/../../{f}", env!("CARGO_MANIFEST_DIR"))).unwrap();
        let hook = repo("packages/tools/hooks/labyrinth-etc-refresh.hook");
        for line in
            ["When = PostTransaction", "Exec = /usr/bin/labyrinth-etc-refresh", "Target = labyrinth-tools", "Target = yggdrasil-lock"]
        {
            assert!(hook.lines().any(|l| l == line), "{line}");
        }
        let kept = repo("profile/not-packaged.txt");
        assert!(FILES.iter().all(|f| kept.lines().any(|l| l == f.path)));
        let recipe = repo("packages/pkgbuilds/labyrinth-tools/PKGBUILD");
        for line in [
            " labyrinth-etc-refresh; do",
            "install -Dm644 \"$_src/hooks/labyrinth-etc-refresh.hook\" \"$pkgdir/usr/share/libalpm/hooks/labyrinth-etc-refresh.hook\"",
        ] {
            assert!(recipe.lines().any(|l| l.ends_with(line)), "{line}");
        }
        for f in FILES {
            assert!(recipe.contains(&format!("profile/airootfs{}\"", f.path)), "its changes make a new build of this package");
        }
    }
}
