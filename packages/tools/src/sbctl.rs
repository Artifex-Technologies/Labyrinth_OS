//! What the programs of this package know of sbctl, in one place: its keys, its list, and what is signed with them. How the
//! keys are kept out of the snapshots is in sbctl/keys.rs.
//!
//! The installer (Yggdrasil's yggdrasil-install-system, when `secure_boot = yes`) makes sbctl's keys in `/var/lib/sbctl/keys`
//! and records each file it signs in sbctl's list, `/var/lib/sbctl/files.json`. It refuses the older layout (keys in
//! `/usr/share/secureboot/keys`, the list in `/usr/share/secureboot/files.db`), so nothing here looks there: a system with
//! that layout was not set up by it.

use crate::boot::{self, at, fat, pe, Signer};
use crate::hibernation::place;
use std::collections::BTreeMap;

pub mod keys;

/// sbctl's keys, which the installer makes when it sets Secure Boot up; the signing key is `db/db.key` in it
pub const KEYS: &str = "/var/lib/sbctl/keys";
/// sbctl's list of what it signs: `{input: {file, output_file}}`
pub const FILES_JSON: &str = "/var/lib/sbctl/files.json";

/// The certificate that belongs to the signing key of the system at ROOT, as a signature holds it (DER). None: it has no keys.
pub fn certificate(root: &str) -> Option<Vec<u8>> {
    certificate_in(&at(root, keys::DIR))
}

/// The same in sbctl's folder DIR.
pub fn certificate_in(dir: &str) -> Option<Vec<u8>> {
    pem(&std::fs::read_to_string(format!("{dir}/keys/db/db.pem")).ok()?, "CERTIFICATE")
}

/// Whether the program FILE is signed with the keys of the system at ROOT.
pub fn signed(root: &str, file: &str) -> bool {
    certificate(root).is_some_and(|c| pe::signed_with(file, &c))
}

/// What the PEM file with this TEXT has as its WHAT (`CERTIFICATE`), in DER. None: there is none, or it was cut short.
fn pem(text: &str, what: &str) -> Option<Vec<u8>> {
    let inside = text.split_once(&format!("-----BEGIN {what}-----"))?.1.split_once(&format!("-----END {what}-----"))?.0;
    crate::agent_rec::unb64(&inside.split_whitespace().collect::<String>()).filter(|der| !der.is_empty())
}

/// The firmware's list of what it starts: four bytes of attributes, then certificates and hashes.
pub const FIRMWARE_DB: &str = "/sys/firmware/efi/efivars/db-d719b2cb-3d3a-4596-a3bc-dad00e67656f";

/// Whether the firmware of the computer whose system is at ROOT takes what the keys there sign. None: that cannot be told, since its list
/// is empty or cannot be read, or there is no certificate.
pub fn enrolled(root: &str) -> Option<bool> {
    takes(root, &at(root, keys::DIR))
}

/// The same of the keys in sbctl's folder DIR.
pub fn takes(root: &str, dir: &str) -> Option<bool> {
    firmware_has(root, &certificate_in(dir)?)
}

/// Whether CERTIFICATE is in the firmware's list. None: that is empty, or cannot be read.
fn firmware_has(root: &str, certificate: &[u8]) -> Option<bool> {
    let list = std::fs::read(at(root, FIRMWARE_DB)).ok().filter(|list| list.len() > 4)?;
    Some(list.windows(certificate.len()).any(|w| w == certificate))
}

/// The kinds of a list in `FIRMWARE_DB`: certificates, and the SHA-256 of single programs (UEFI's `EFI_CERT_X509_GUID`, `EFI_CERT_SHA256_GUID`).
const CERTIFICATES: [u8; 16] = [0xa1, 0x59, 0xc0, 0xa5, 0xe4, 0x94, 0xa7, 0x4a, 0x87, 0xb5, 0xab, 0x15, 0x5c, 0x2b, 0xf0, 0x72];
const PROGRAMS: [u8; 16] = [0x26, 0x16, 0xc4, 0xc1, 0x4c, 0x50, 0x92, 0x40, 0xac, 0xa9, 0x41, 0xf9, 0x36, 0x93, 0x43, 0x28];

/// Whether the firmware starts the program FILE while Secure Boot is on, as far as its list says: that has the certificate that signed it, or
/// the program itself. None: that cannot be told, since the list is empty, cannot be read, or has something of another kind in it. (A
/// certificate in it that only issued the signer's is not seen, sbctl's are their own; nor is the list of what is forbidden.)
pub fn firmware_starts(root: &str, file: &str) -> Option<bool> {
    let list = std::fs::read(at(root, FIRMWARE_DB)).ok().filter(|list| list.len() > 4)?;
    let (mut known, mut sum) = (true, None);
    for (kind, one) in entries(&list[4..])? {
        let starts = match kind {
            CERTIFICATES => pe::signed_with(file, one),
            PROGRAMS => sum.get_or_insert_with(|| pe::sum(file)).as_ref().is_some_and(|sum| sum == one),
            _ => {
                known = false;
                false
            }
        };
        if starts {
            return Some(true);
        }
    }
    known.then_some(false)
}

/// What is in the firmware's LIST, each with its kind: lists one after the other, each with its kind (16 bytes), its size, the size of a header
/// of its own, and that of each entry, which begins with who put it there (16 bytes). None: it is not in order.
fn entries(mut list: &[u8]) -> Option<Vec<([u8; 16], &[u8])>> {
    let mut all = vec![];
    while !list.is_empty() {
        let kind = list.get(..16)?.try_into().ok()?;
        let size = |at: usize| Some(u32::from_le_bytes(list.get(at..at + 4)?.try_into().ok()?) as usize);
        let (whole, own, each) = (size(16)?, size(20)?, size(24)?);
        let inside = list.get(..whole)?.get(28usize.checked_add(own)?..)?;
        if each <= 16 || inside.len() % each != 0 {
            return None;
        }
        all.extend(inside.chunks(each).map(|one| (kind, &one[16..])));
        list = &list[whole..];
    }
    Some(all)
}

/// Why nothing is signed again with keys that the firmware does not take: what it does take would go.
pub const NOT_ENROLLED: &str = "Secure Boot is on, but the firmware doesn't have the current Secure Boot keys";

/// Whether sbctl's list (the text of files.json) names FILE: as an entry's key, or as the `file` of one. A list that cannot be
/// read names nothing.
pub fn files_json_names(json: &str, file: &str) -> bool {
    match serde_json::from_str::<serde_json::Value>(json) {
        Ok(serde_json::Value::Object(m)) => {
            m.contains_key(file) || m.values().any(|e| e.get("file").and_then(serde_json::Value::as_str) == Some(file))
        }
        _ => false,
    }
}

/// Each file that the list (the text of files.json) has sbctl sign, in order. A list that cannot be read has none.
pub fn files(json: &str) -> Vec<String> {
    let list = serde_json::from_str::<BTreeMap<String, serde_json::Value>>(json).unwrap_or_default();
    let file = |(key, entry): (String, serde_json::Value)| entry["file"].as_str().map_or(key, String::from);
    list.into_iter().map(file).collect()
}

/// Whether the list (the text of files.json) is as sbctl writes it, each entry with its signed file, and has something in it: the installer
/// puts systemd-boot there, so an empty one has lost what was in it. (Yggdrasil's `secure_boot::signed_outputs` takes that one too.)
pub fn is_list(json: &str) -> bool {
    let list = serde_json::from_str::<BTreeMap<String, serde_json::Value>>(json).unwrap_or_default();
    !list.is_empty() && list.values().all(|entry| entry["output_file"].as_str().is_some_and(|file| !file.is_empty()))
}

/// Of the same list each program that has its signed copy in a file of its own, with that file.
pub fn copies(json: &str) -> Vec<(String, String)> {
    let list = serde_json::from_str::<BTreeMap<String, serde_json::Value>>(json).unwrap_or_default();
    let both = |entry: &serde_json::Value| Some((entry["file"].as_str()?.to_string(), entry["output_file"].as_str()?.to_string()));
    list.values().filter_map(both).filter(|(file, copy)| file != copy && !copy.is_empty()).collect()
}

/// COPY, the signed copy of the program FILE, made anew by SIGN in the folder WORK. FILE and COPY are paths in the system at ROOT. Err: why
/// not; the one that is there is left as it is then.
///
/// sbctl 0.18 reads the copy that is there before it writes over it. An empty one, or one with a wrong part in it, makes it fail, and one
/// that is cut short makes it crash, before it has signed the rest of its list. Which damage there is is not asked: signing takes a few
/// milliseconds, and the new copy takes the old one's place whole, on the disk.
pub fn copy_anew(root: &str, file: &str, copy: &str, work: &str, sign: Signer) -> Result<(), String> {
    let program = place(root, file).and_then(std::fs::read).map_err(|e| format!("{file}: {e}"))?;
    let (folder, name) = copy.rsplit_once('/').ok_or("its path isn't complete")?;
    // (as sbctl does it, a copy that is a link stays one: what it leads to is written)
    let to = place(root, copy).or_else(|_| Ok(format!("{}/{name}", place(root, &format!("{folder}/"))?)));
    let to = to.map_err(|e: std::io::Error| format!("{copy}: {e}"))?;
    let signed = boot::signed_program(&program, work, sign)?;
    fat::write(&fat::Real, root, &to, &signed)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::testutil::TempDir;

    /// For the tests: the system at ROOT has keys with this certificate, as sbctl keeps them.
    pub fn keys(root: &str, cert: &[u8]) {
        std::fs::create_dir_all(at(root, &format!("{KEYS}/db"))).unwrap();
        let lines: Vec<String> =
            crate::agent_rec::b64(cert).as_bytes().chunks(64).map(|l| String::from_utf8(l.to_vec()).unwrap()).collect();
        let pem = format!("-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n", lines.join("\n"));
        std::fs::write(at(root, &format!("{KEYS}/db/db.pem")), pem).unwrap();
    }

    #[test]
    fn the_programs_with_a_signed_copy_of_their_own() {
        let list = r#"{"/a":{"file":"/a","output_file":"/a"},"/b":{"file":"/b","output_file":"/b.signed"},"/c":{"file":"/c"},
            "/d":{"file":"/d","output_file":""}}"#;
        assert_eq!(copies(list), [("/b".to_string(), "/b.signed".to_string())]);
        assert!(["", "[1]", "{}", "not json", r#"{"a":1}"#].iter().all(|list| copies(list).is_empty()));
    }

    #[test]
    fn a_list_to_go_by() {
        let entry = r#"{"/b":{"file":"/b","output_file":"/b.signed"}}"#;
        assert!(is_list(entry));
        let without = r#"{"/b":{"file":"/b","output_file":"/b.signed"},"/c":{"file":"/c","output_file":""}}"#;
        for bad in ["", "{}", "null", "[1]", &entry[..20], "\0\0\0", without, r#"{"/c":{"file":"/c"}}"#, r#"{"/c":1}"#] {
            assert!(!is_list(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_link_leads_where_it_leads_in_that_system() {
        let t = TempDir::new();
        let (root, cert) = (t.p("system"), b"this computer's certificate");
        keys(&root, cert);
        let (program, mut good) = (pe::tests::stub(), pe::tests::stub());
        pe::tests::sign_with(&mut good, cert);
        std::fs::create_dir_all(format!("{root}/boot")).unwrap();
        std::fs::write(format!("{root}/boot/a.efi"), &program).unwrap();
        // to the folder of that name in that system, not to this computer's, and a copy that is a link itself
        std::os::unix::fs::symlink("/boot", format!("{root}/efi")).unwrap();
        std::os::unix::fs::symlink("../../../../../../../../boot/b.signed", format!("{root}/link")).unwrap();
        let sign = |_: &str, out: &str| std::fs::write(out, &good).map_err(|e| e.to_string());
        for (copy, made) in [("/efi/a.signed", "a.signed"), ("/link", "b.signed")] {
            let made = format!("{root}/boot/{made}");
            std::fs::write(&made, "damaged").unwrap();
            assert_eq!(copy_anew(&root, "/efi/a.efi", copy, &t.p("work"), &sign), Ok(()));
            assert!(std::fs::read(&made).unwrap() == good, "{copy}");
        }
        assert!(std::fs::symlink_metadata(format!("{root}/link")).unwrap().is_symlink());
        assert!(copy_anew(&root, "/efi/gone.efi", "/link", &t.p("work"), &sign).unwrap_err().starts_with("/efi/gone.efi: "));
        assert!(copy_anew(&root, "/efi/a.efi", "/gone/a.signed", &t.p("work"), &sign).unwrap_err().starts_with("/gone/a.signed: "));
    }

    /// For the tests: what the firmware's file has when these CERTIFICATES are in its list, and these sums of PROGRAMS.
    pub fn firmware_list(certificates: &[&[u8]], programs: &[[u8; 32]]) -> Vec<u8> {
        let list = |kind: [u8; 16], all: &[&[u8]]| {
            let each = 16 + all[0].len();
            let sizes = [28 + all.len() * each, 0, each].map(|n| (n as u32).to_le_bytes());
            [&kind[..], &sizes.concat(), &all.iter().map(|one| [&[7; 16][..], one].concat()).collect::<Vec<_>>().concat()].concat()
        };
        let mut b = vec![7, 0, 0, 0];
        b.extend(certificates.iter().flat_map(|one| list(CERTIFICATES, &[one])));
        if !programs.is_empty() {
            b.extend(list(PROGRAMS, &programs.iter().map(|sum| &sum[..]).collect::<Vec<_>>()));
        }
        b
    }

    #[test]
    fn what_the_firmware_starts() {
        let t = TempDir::new();
        let (root, file) = (t.p(""), t.p("a.efi"));
        let (mine, other) = (&b"my certificate"[..], &b"the certificate of the maker"[..]);
        let db = t.p(&FIRMWARE_DB[1..]);
        std::fs::create_dir_all(std::path::Path::new(&db).parent().unwrap()).unwrap();
        let (unsigned, mut signed) = (pe::tests::stub(), pe::tests::stub());
        pe::tests::sign_with(&mut signed, mine);
        let asked = |program: &[u8], list: &[u8]| {
            std::fs::write(&file, program).unwrap();
            std::fs::write(&db, list).unwrap();
            firmware_starts(&root, &file)
        };
        std::fs::write(&file, &unsigned).unwrap();
        assert_eq!(firmware_starts(&root, &file), None, "there is no list");
        let sum = pe::sum(&file).unwrap();
        std::fs::write(&file, &signed).unwrap();
        assert_eq!(pe::sum(&file), Some(sum), "a signature is not in the sum");
        for (program, list, starts) in [
            (&signed, firmware_list(&[other, mine], &[]), Some(true)),
            (&signed, firmware_list(&[other], &[]), Some(false)),
            (&unsigned, firmware_list(&[other, mine], &[]), Some(false)),
            (&unsigned, firmware_list(&[mine], &[[1; 32]]), Some(false)),
            (&unsigned, firmware_list(&[mine], &[[1; 32], sum]), Some(true)),
            (&signed, firmware_list(&[], &[sum]), Some(true)),
            (&unsigned, firmware_list(&[], &[]), None),
        ] {
            assert_eq!(asked(program, &list), starts, "{list:?}");
        }
        // one of another kind may be what starts it, and a list that is not in order says nothing
        let good = firmware_list(&[mine], &[]);
        let mut odd = firmware_list(&[other], &[]);
        odd[4] ^= 1;
        assert_eq!(asked(&unsigned, &odd), None);
        assert_eq!(asked(&signed, &[&odd[..], &good[4..]].concat()), Some(true));
        for len in 5..good.len() {
            assert_eq!(asked(&unsigned, &good[..len]), None, "{len}");
        }
        for (at, n) in [(20, 0u32), (20, u32::MAX), (24, 1), (24, u32::MAX), (28, 0), (28, 16), (28, 17)] {
            let mut bad = good.clone();
            bad[at..at + 4].copy_from_slice(&n.to_le_bytes());
            assert_eq!(asked(&unsigned, &bad), None, "{at} {n}");
        }
    }

    #[test]
    fn the_certificate_and_whether_the_firmware_takes_it() {
        let t = TempDir::new();
        let root = t.p("");
        let cert: Vec<u8> = (0..=255).chain(0..99).collect();
        assert_eq!((certificate(&root), enrolled(&root)), (None, None));
        keys(&root, &cert);
        assert_eq!((certificate(&root).as_ref(), enrolled(&root)), (Some(&cert), None), "no list of the firmware's");
        let db = t.p(&FIRMWARE_DB[1..]);
        std::fs::create_dir_all(db.rsplit_once('/').unwrap().0).unwrap();
        std::fs::write(&db, [&[7, 0, 0, 0][..], b"another one's", &cert, b"and more"].concat()).unwrap();
        assert_eq!(enrolled(&root), Some(true));
        std::fs::write(&db, [&[7, 0, 0, 0][..], b"another one's", &cert[1..]].concat()).unwrap();
        assert_eq!(enrolled(&root), Some(false));
        for empty in [&[7, 0, 0, 0][..], &[]] {
            std::fs::write(&db, empty).unwrap();
            assert_eq!(enrolled(&root), None);
        }
        std::fs::write(&db, [&[7, 0, 0, 0][..], b"another one's"].concat()).unwrap();
        for without in ["", "-----BEGIN CERTIFICATE-----\n-----END CERTIFICATE-----\n"] {
            std::fs::write(at(&root, &format!("{KEYS}/db/db.pem")), without).unwrap();
            assert_eq!((certificate(&root), enrolled(&root)), (None, None), "a file without a certificate");
        }
    }

    #[test]
    fn the_list_names_a_file_as_a_key_or_as_its_file() {
        let a = r#"{"/boot/vmlinuz-linux":{"file":"/boot/vmlinuz-linux","output_file":"/boot/vmlinuz-linux"}}"#;
        assert!(files_json_names(a, "/boot/vmlinuz-linux"));
        assert!(!files_json_names(a, "/boot/vmlinuz-linux-lts"));
        let b = r#"{"k":{"file":"/x/y.efi","output_file":"/x/y.efi.signed"}}"#;
        assert!(files_json_names(b, "/x/y.efi") && files_json_names(b, "k") && !files_json_names(b, "/x/y.efi.signed"));
        assert!(
            !files_json_names("", "k")
                && !files_json_names("{}", "k")
                && !files_json_names("[1]", "k")
                && !files_json_names("not json", "k")
        );
        let two = format!("{},{}", &b[..b.len() - 1], &a[1..]);
        assert_eq!(files(&two), ["/boot/vmlinuz-linux", "/x/y.efi"]);
        assert_eq!(files(r#"{"/a.efi":{}}"#), ["/a.efi"]);
        assert!(["", "{}", "[1]", "not json"].iter().all(|text| files(text).is_empty()));
    }
}
