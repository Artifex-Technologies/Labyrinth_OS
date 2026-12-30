//! `labyrinth-publish-repo sign ISO...`: a signature beside an ISO, NAME.iso.sig, made with Labyrinth's key (LAB-256). The ISO is
//! built by root and the key belongs to the account that publishes, so signing is a step of its own after scripts/build.sh. A
//! signature says "this is an image I release": a test image gets none. It is made only for an ISO that still has the checksum
//! written beside it when it was built, so a file changed or broken since then is never signed.

use crate::cmd::{Cmd, R};
use crate::publish::say;
use sha2::{Digest, Sha256};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

/// NAME.iso + ".sha256", ".sig", ...
fn beside(iso: &Path, ext: &str) -> PathBuf {
    let mut p = iso.as_os_str().to_os_string();
    p.push(ext);
    p.into()
}

fn sha256(p: &Path) -> R<String> {
    let mut hash = Sha256::new();
    let read = fs::File::open(p).and_then(|mut f| std::io::copy(&mut f, &mut hash));
    read.map_err(|e| format!("error: cannot read {}: {e}", p.display()))?;
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The ISO's checksum. An ISO that does not have the one in NAME.iso.sha256, or whose list is about another file, is refused.
fn as_built(iso: &Path) -> R<String> {
    let Some(name) = iso.file_name().filter(|n| Path::new(n).extension() == Some(OsStr::new("iso"))) else {
        return Err(format!("error: {} is not named like an ISO", iso.display()));
    };
    let list = beside(iso, ".sha256");
    let line = fs::read_to_string(&list).map_err(|e| {
        format!(
            "error: cannot read {}: {e} (scripts/build.sh writes the checksum with the ISO; nothing is signed without it)",
            list.display()
        )
    })?;
    let sum = sha256(iso)?;
    if line.trim_end() != format!("{sum}  {}", name.to_string_lossy()) {
        return Err(format!("error: {} does not have the checksum in {}: not signed", iso.display(), list.display()));
    }
    Ok(sum)
}

/// Whether SIG is this key's own good signature of ISO: gpg's status line names the key, whatever else is in the keyring.
fn signed_by(gnupg: &OsStr, key: &str, sig: &Path, iso: &Path) -> R<bool> {
    let verify = Cmd::new(["gpg", "--batch", "--status-fd", "1", "--verify"]).arg(sig).arg(iso).env("GNUPGHOME", gnupg);
    let Some(said) = verify.text_or_none()? else { return Ok(false) };
    Ok(said.lines().any(|l| l.starts_with("[GNUPG:] VALIDSIG ") && l.ends_with(&format!(" {key}"))))
}

/// The signature of each ISO, checked after it is written. All are looked at first: nothing is signed when one is not as it should be.
pub fn sign(isos: &[PathBuf], gnupg: &OsStr, key: &str) -> R<()> {
    if !Cmd::new(["gpg", "--batch", "--list-secret-keys", key]).env("GNUPGHOME", gnupg).quiet_ok()? {
        return Err(format!("error: the signing key {key} is not in {} (docs/PACKAGE_REPO.md, \"The key\")", gnupg.to_string_lossy()));
    }
    for iso in isos {
        as_built(iso)?;
    }
    for iso in isos {
        let sig = beside(iso, ".sig");
        if sig.is_file() && signed_by(gnupg, key, &sig, iso)? {
            say(&format!("already signed: {}", sig.display()));
            continue;
        }
        // written under another name and checked before it gets its own: NAME.iso.sig is never a half or a wrong one
        let part = beside(iso, ".sig.part");
        let made = Cmd::new(["gpg", "--batch", "--yes", "--local-user", key, "--detach-sign", "--no-armor", "--output"])
            .arg(&part)
            .arg(iso)
            .env("GNUPGHOME", gnupg)
            .quiet()
            .and_then(|()| {
                if !signed_by(gnupg, key, &part, iso)? {
                    return Err(format!("error: the signature made for {} does not check", iso.display()));
                }
                // once more: another file may have taken its name since the first look
                let sum = as_built(iso)?;
                fs::rename(&part, &sig).map_err(|e| format!("error: cannot write {}: {e}", sig.display()))?;
                Ok(sum)
            });
        if made.is_err() {
            let _ = fs::remove_file(&part);
        }
        // (two images can have the same name: the checksum says which one it was)
        say(&format!("signed: {} (the image's SHA-256: {})", sig.display(), made?));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A folder with a GnuPG home of its own, two made-up keys (the first one is "Labyrinth's") and an ISO with its checksum. The
    /// agent gpg starts for the home ends with it.
    struct Lab(PathBuf, Vec<String>);

    impl Lab {
        fn new(name: &str) -> Lab {
            // short: the agent's socket is in the home, and a socket's path may have 107 characters
            let d = std::env::temp_dir().join(format!("lpr-iso-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            fs::create_dir_all(d.join("g")).unwrap();
            fs::set_permissions(d.join("g"), fs::Permissions::from_mode(0o700)).unwrap();
            let mut lab = Lab(d, vec![]);
            for who in ["Made up", "Somebody else"] {
                lab.gpg(&["--batch", "--passphrase", "", "--quick-generate-key", who, "ed25519", "sign", "never"]).quiet().unwrap();
            }
            let keys = lab.gpg(&["--batch", "--with-colons", "--list-secret-keys"]).text().unwrap();
            lab.1 = keys.lines().filter_map(|l| l.strip_prefix("fpr:::::::::")).map(|l| l.trim_end_matches(':').to_string()).collect();
            assert_eq!(lab.1.len(), 2, "{keys}");
            lab.iso("a.iso");
            lab
        }
        fn gpg(&self, args: &[&str]) -> Cmd {
            Cmd::new(["gpg"]).args(args).env("GNUPGHOME", self.0.join("g"))
        }
        fn iso(&self, name: &str) -> PathBuf {
            let p = self.0.join(name);
            fs::write(&p, format!("the image {name}")).unwrap();
            fs::write(beside(&p, ".sha256"), format!("{}  {name}\n", sha256(&p).unwrap())).unwrap();
            p
        }
        fn sign(&self, isos: &[&Path]) -> R<()> {
            sign(&isos.iter().map(|p| p.to_path_buf()).collect::<Vec<_>>(), self.0.join("g").as_os_str(), &self.1[0])
        }
        fn good(&self, iso: &Path) -> bool {
            signed_by(self.0.join("g").as_os_str(), &self.1[0], &beside(iso, ".sig"), iso).unwrap()
        }
    }

    impl Drop for Lab {
        fn drop(&mut self) {
            let _ = Cmd::new(["gpgconf", "--kill", "all"]).env("GNUPGHOME", self.0.join("g")).quiet();
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn an_iso_gets_a_signature_that_checks_and_keeps_it() {
        let lab = Lab::new("ok");
        let (a, b) = (lab.0.join("a.iso"), lab.iso("b.iso"));
        lab.sign(&[&a, &b]).unwrap();
        assert!(lab.good(&a) && lab.good(&b));
        assert!(!beside(&a, ".sig.part").exists());
        let first = fs::read(beside(&a, ".sig")).unwrap();
        lab.sign(&[&a]).unwrap();
        assert_eq!(fs::read(beside(&a, ".sig")).unwrap(), first, "a good signature stays as it is");
        // a new image of the same name: the signature from before does not count
        lab.iso("a.iso");
        fs::write(&a, "a new image").unwrap();
        fs::write(beside(&a, ".sha256"), format!("{}  a.iso\n", sha256(&a).unwrap())).unwrap();
        assert!(!lab.good(&a));
        lab.sign(&[&a]).unwrap();
        assert!(lab.good(&a));
    }

    #[test]
    fn another_keys_signature_is_not_taken_for_ours() {
        let lab = Lab::new("other");
        let a = lab.0.join("a.iso");
        let sig = beside(&a, ".sig");
        lab.gpg(&["--batch", "--local-user", &lab.1[1], "--detach-sign", "--output"]).arg(&sig).arg(&a).quiet().unwrap();
        assert!(!lab.good(&a), "a good signature, but of another key");
        lab.sign(&[&a]).unwrap();
        assert!(lab.good(&a));
    }

    #[test]
    fn nothing_is_signed_when_one_iso_is_not_what_was_built() {
        let lab = Lab::new("no");
        let (a, b) = (lab.0.join("a.iso"), lab.iso("b.iso"));
        fs::write(&b, "changed since").unwrap();
        assert!(lab.sign(&[&a, &b]).unwrap_err().contains("does not have the checksum"));
        fs::remove_file(beside(&b, ".sha256")).unwrap();
        assert!(lab.sign(&[&a, &b]).unwrap_err().contains("b.iso.sha256"));
        // the right sum, but in another ISO's list
        fs::write(&b, "the image a.iso").unwrap();
        fs::copy(beside(&a, ".sha256"), beside(&b, ".sha256")).unwrap();
        assert!(lab.sign(&[&a, &b]).unwrap_err().contains("does not have the checksum"));
        assert!(lab.sign(&[&beside(&a, ".sha256")]).unwrap_err().contains("not named like an ISO"));
        assert!(!beside(&a, ".sig").exists());
    }

    #[test]
    fn without_the_key_it_says_so() {
        let lab = Lab::new("key");
        let e = sign(&[lab.0.join("a.iso")], lab.0.join("g").as_os_str(), crate::publish::KEY).unwrap_err();
        assert!(e.contains(crate::publish::KEY) && e.contains("is not in"), "{e}");
    }
}
