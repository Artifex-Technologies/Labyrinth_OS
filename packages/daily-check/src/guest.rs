//! What the day's logic (day.rs) asks of the VM. vm.rs is the real one; the tests have one that is made up.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::shell::Said;

/// What went wrong with the VM itself.
#[derive(Clone, Debug, PartialEq)]
pub enum Trouble {
    /// The computer it runs on: QEMU does not start, no room on the disk.
    Computer(String),
    /// The system in it did not come up, went away, or did not answer.
    Guest(String),
}

/// A VM's disk with its firmware's variables.
#[derive(Clone, Debug, PartialEq)]
pub struct Disk {
    pub image: PathBuf,
    pub vars: PathBuf,
}

impl Disk {
    pub fn named(folder: &Path, name: &str) -> Disk {
        Disk { image: folder.join(format!("{name}.qcow2")), vars: folder.join(format!("{name}.vars")) }
    }
}

pub trait Guest {
    /// Installs the image onto a new disk, with the shell in it.
    fn install(&mut self, iso: &Path, disk: &Disk) -> Result<(), Trouble>;
    /// `to` starts as `from` is; what happens on it does not reach `from`.
    fn fork(&mut self, from: &Disk, to: &Disk) -> Result<(), Trouble>;
    /// `to` becomes a disk of its own with all that `from` has. `from` may stand on the disk whose place `to` takes later: they are
    /// never the same file.
    fn whole(&mut self, from: &Disk, to: &Disk) -> Result<(), Trouble>;
    /// `to` becomes a layer on `base`: what `from` has and `base` has not. `from` is of no use after that.
    fn layer(&mut self, from: &Disk, base: &Disk, to: &Disk) -> Result<(), Trouble>;
    fn start(&mut self, disk: &Disk) -> Result<(), Trouble>;
    /// Restarts from inside and waits for the system to be there again.
    fn restart(&mut self) -> Result<(), Trouble>;
    /// Switches off from inside; one that does not end in time is ended.
    fn stop(&mut self) -> Result<(), Trouble>;
    fn ask(&mut self, script: &str, limit: Duration) -> Result<Said, Trouble>;
    fn type_text(&mut self, text: &str) -> Result<(), Trouble>;
    /// Whether the screen shows something, looked at for up to `limit`; the last picture is kept under this name.
    fn screen(&mut self, name: &str, limit: Duration) -> Result<bool, Trouble>;
    /// The same, and it has to be the picture `other` once more, or (`same` is false) another one.
    fn screen_beside(&mut self, name: &str, other: &str, same: bool, limit: Duration) -> Result<bool, Trouble>;
    /// Whether the computer it runs on reaches the internet itself.
    fn online(&mut self) -> bool;
    /// Whether the sound card got the test tone since the last start.
    fn heard_the_tone(&mut self) -> bool;
}
