//! What labyrinth-rescue and labyrinth-fwupd-secure-boot both know of sbctl's files, in one place.
//!
//! The installer (Yggdrasil's yggdrasil-install-system, when `secure_boot = yes`) makes sbctl's keys in `/var/lib/sbctl/keys`
//! and records each file it signs in sbctl's list, `/var/lib/sbctl/files.json`. It refuses the older layout (keys in
//! `/usr/share/secureboot/keys`, the list in `/usr/share/secureboot/files.db`), so neither program looks there: a system with
//! that layout was not set up by it.

use crate::boot::at;
use std::collections::BTreeMap;

/// sbctl's keys, which the installer makes when it sets Secure Boot up; the signing key is `db/db.key` in it
pub const KEYS: &str = "/var/lib/sbctl/keys";
/// sbctl's list of what it signs: `{input: {file, output_file}}`
pub const FILES_JSON: &str = "/var/lib/sbctl/files.json";

/// The certificate that belongs to the signing key of the system at ROOT, as a signature holds it (DER). None: it has no keys.
pub fn certificate(root: &str) -> Option<Vec<u8>> {
    let pem = std::fs::read_to_string(at(root, &format!("{KEYS}/db/db.pem"))).ok()?;
    let text = pem.split_once("-----BEGIN CERTIFICATE-----")?.1.split_once("-----END CERTIFICATE-----")?.0;
    crate::agent_rec::unb64(&text.split_whitespace().collect::<String>()).filter(|der| !der.is_empty())
}

/// The firmware's list of what it starts: four bytes of attributes, then certificates and hashes.
const FIRMWARE_DB: &str = "/sys/firmware/efi/efivars/db-d719b2cb-3d3a-4596-a3bc-dad00e67656f";

/// Whether the firmware of the computer whose system is at ROOT takes what the keys there sign.
pub fn enrolled(root: &str) -> bool {
    let db = std::fs::read(at(root, FIRMWARE_DB)).unwrap_or_default();
    certificate(root).is_some_and(|c| db.windows(c.len()).any(|w| w == c))
}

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
    fn the_certificate_and_whether_the_firmware_takes_it() {
        let t = TempDir::new();
        let root = t.p("");
        let cert: Vec<u8> = (0..=255).chain(0..99).collect();
        assert_eq!((certificate(&root), enrolled(&root)), (None, false));
        keys(&root, &cert);
        assert_eq!((certificate(&root).as_ref(), enrolled(&root)), (Some(&cert), false), "no list of the firmware's");
        let db = t.p(&FIRMWARE_DB[1..]);
        std::fs::create_dir_all(db.rsplit_once('/').unwrap().0).unwrap();
        std::fs::write(&db, [&[7, 0, 0, 0][..], b"another one's", &cert, b"and more"].concat()).unwrap();
        assert!(enrolled(&root));
        std::fs::write(&db, [&[7, 0, 0, 0][..], b"another one's", &cert[1..]].concat()).unwrap();
        assert!(!enrolled(&root));
        std::fs::write(at(&root, &format!("{KEYS}/db/db.pem")), "").unwrap();
        assert_eq!((certificate(&root), enrolled(&root)), (None, false), "a file without a certificate");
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
