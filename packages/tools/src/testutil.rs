//! For the unit tests: a temporary folder that goes away, and one lock for the tests that set environment variables (they are
//! the process's, shared by the tests running at the same time).

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};

pub struct TempDir(pub PathBuf);

impl Default for TempDir {
    fn default() -> TempDir {
        TempDir::new()
    }
}

impl TempDir {
    pub fn new() -> TempDir {
        static N: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!("labyrinth-tools-unit-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        TempDir(std::fs::canonicalize(&p).unwrap())
    }

    /// A path under it, as text.
    pub fn p(&self, rel: &str) -> String {
        self.0.join(rel).to_string_lossy().into_owned()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A stand-in program at PATH: `#!/bin/sh` and the body. A program of its own writes it, so that no thread here ever holds it
/// open for writing: a child another test starts at that moment would inherit that handle, and running the script would then
/// fail with "Text file busy" (ETXTBSY).
pub fn script(path: &str, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let text = format!("#!/bin/sh\n{body}\n");
    let written = std::process::Command::new("/bin/sh").args(["-c", "printf %s \"$1\" > \"$0\"", path, &text]).status();
    assert!(written.is_ok_and(|s| s.success()), "{path} is written");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

static ENV: Mutex<()> = Mutex::new(());

/// Held while a test sets and reads environment variables.
pub fn env_lock() -> MutexGuard<'static, ()> {
    ENV.lock().unwrap_or_else(|e| e.into_inner())
}

/// A string variable of the firmware as efivarfs gives it: four bytes of attributes, then UTF-16LE up to a NUL.
pub fn efi_variable(text: &str) -> Vec<u8> {
    let mut raw = vec![6, 0, 0, 0];
    raw.extend(text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    raw
}
