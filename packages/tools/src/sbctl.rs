//! What labyrinth-rescue and labyrinth-fwupd-secure-boot both know of sbctl's files, in one place.
//!
//! The installer (Yggdrasil's yggdrasil-install-system, when `secure_boot = yes`) makes sbctl's keys in `/var/lib/sbctl/keys`
//! and records each file it signs in sbctl's list, `/var/lib/sbctl/files.json`. It refuses the older layout (keys in
//! `/usr/share/secureboot/keys`, the list in `/usr/share/secureboot/files.db`), so neither program looks there: a system with
//! that layout was not set up by it.

/// sbctl's keys, which the installer makes when it sets Secure Boot up; the signing key is `db/db.key` in it
pub const KEYS: &str = "/var/lib/sbctl/keys";
/// sbctl's list of what it signs: `{input: {file, output_file}}`
pub const FILES_JSON: &str = "/var/lib/sbctl/files.json";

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

#[cfg(test)]
mod tests {
    use super::*;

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
    }
}
