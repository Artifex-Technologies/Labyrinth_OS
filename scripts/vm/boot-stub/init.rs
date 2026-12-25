//! The only program of the start-up image that scripts/vm/boot-stub.sh starts in its VM: it says on the serial console what
//! reached the running system from outside the signed image, then switches the VM off. No crates: plain rustc builds it.
use std::ffi::{c_char, c_int, c_ulong, c_void};
use std::fs;
use std::path::Path;

unsafe extern "C" {
    fn mount(source: *const c_char, target: *const c_char, kind: *const c_char, flags: c_ulong, data: *const c_void) -> c_int;
    fn reboot(command: c_int) -> c_int;
}
const RB_POWER_OFF: c_int = 0x4321_fedc;

fn main() {
    for (kind, target) in [(c"devtmpfs", c"/dev"), (c"proc", c"/proc"), (c"sysfs", c"/sys")] {
        // SAFETY: C strings that live as long as the program, and no data
        unsafe { mount(kind.as_ptr(), target.as_ptr(), kind.as_ptr(), 0, std::ptr::null()) };
    }
    // SAFETY: as above
    unsafe { mount(c"efivarfs".as_ptr(), c"/sys/firmware/efi/efivars".as_ptr(), c"efivarfs".as_ptr(), 0, std::ptr::null()) };
    let line = fs::read_to_string("/proc/cmdline").unwrap_or_default();
    let secure = fs::read("/sys/firmware/efi/efivars/SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c").ok().and_then(|v| v.get(4).copied());
    let mut said = String::new();
    let mut tell = |what: &str, how: &str| said += &format!("RESULT {what} {how}\n");
    // for every image and for this one, system and configuration extensions: all four, none, or some of them
    let extensions = ["global_sysext", "sysext", "global_confext", "confext"]
        .iter()
        .filter(|d| Path::new(&format!("/.extra/{d}/outside.{}.raw", d.trim_start_matches("global_"))).exists())
        .count();
    tell("extensions", ["no", "some", "some", "some", "yes"][extensions]);
    let mut say = |what: &str, is: bool| tell(what, if is { "yes" } else { "no" });
    say("secure-boot", secure == Some(1));
    say("own-command-line", line.split_whitespace().any(|w| w == "stub.own"));
    say("menu-entry-initrd", Path::new("/from-the-menu-entry").exists());
    say("global-credential", Path::new("/.extra/global_credentials/outside.cred").exists());
    say("image-credential", Path::new("/.extra/credentials/outside.cred").exists());
    for addon in ["addon", "entry-addon", "unsigned-addon"] {
        say(addon, line.split_whitespace().any(|w| w.strip_prefix("stub.") == Some(addon)));
    }
    say("smbios-word", line.split_whitespace().any(|w| w == "stub.smbios"));
    said += "RESULT end\n";
    let _ = fs::write("/dev/ttyS0", said);
    // the serial line is slow and nothing waits for it at power-off
    std::thread::sleep(std::time::Duration::from_millis(300));
    // SAFETY: no arguments but the command; it ends the VM
    unsafe { reboot(RB_POWER_OFF) };
}
