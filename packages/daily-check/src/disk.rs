//! What this program puts onto the test disk. The kept disk lies in GitHub's cache of the repository, which a workflow of a pull
//! request from a fork can read too. So: nothing that is not public. All of it is here, fixed in the program: the account with its
//! password for the test only, and the unit of the shell. QEMU gets no folder of the computer's and none of its environment
//! (vm.rs), so nothing else can come in.

pub const LOGIN: &str = "test";
pub const PASSWORD: &str = "test-password";
/// What the lock screen must not open for.
pub const WRONG_PASSWORD: &str = "wrong-password";
pub const SHELL_UNIT: &str = include_str!("guest/shell.service");

/// The plan of the unattended install: the whole disk, unencrypted, since nobody types a disk's password here.
pub const PLAN: &str = r#"{"disk": "/dev/vda", "mode": "erase", "encrypt": false, "encrypt_password": "",
 "user": {"name": "Test", "login": "test", "password": "test-password"},
 "hostname": "vm-test", "timezone": "UTC", "locale": "en_US.UTF-8", "keymap": "us", "keymap_variant": "", "updates": false}"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_test_account_is_on_the_disk() {
        let plan: serde_json::Value = serde_json::from_str(PLAN).unwrap();
        assert_eq!(plan["user"], serde_json::json!({"name": "Test", "login": LOGIN, "password": PASSWORD}));
        let mut keys: Vec<&str> = plan.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        // a new field of the plan is to be looked at here first: is it public?
        assert_eq!(
            keys,
            [
                "disk",
                "encrypt",
                "encrypt_password",
                "hostname",
                "keymap",
                "keymap_variant",
                "locale",
                "mode",
                "timezone",
                "updates",
                "user"
            ]
        );
        assert_eq!((plan["encrypt_password"].as_str(), plan["hostname"].as_str()), (Some(""), Some("vm-test")));
    }

    #[test]
    fn the_unit_and_the_scripts_take_nothing_from_outside() {
        let scripts = [SHELL_UNIT, include_str!("guest/put-shell.sh"), include_str!("guest/sound.sh")];
        for s in scripts.iter().chain(&crate::day::SCRIPTS).chain(&crate::look::SCRIPTS) {
            for word in ["GITHUB", "SECRET", "EnvironmentFile", "PassEnvironment", "LoadCredential"] {
                assert!(!s.contains(word), "{word}");
            }
            assert!(!s.to_lowercase().contains("token"));
        }
    }
}
