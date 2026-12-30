//! The VM itself: QEMU with KVM and OVMF, no window, a disk, a network card and a sound card whose output goes into a file. It gets
//! nothing of the computer's: an environment with PATH alone, no shared folder, no file but its disks, the image and the plan.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::disk::{PLAN, SHELL_UNIT};
use crate::guest::{Disk, Guest, Trouble};
use crate::look::NETWORK;
use crate::qmp::Qmp;
use crate::shell::{ask, encode, Said};
use crate::{screen, sound, R};

const PATH: &str = "/usr/bin:/bin";
/// Until the shell answers after a start: a slow computer, a disk that is checked first.
const START: Duration = Duration::from_secs(300);
const STOP: Duration = Duration::from_secs(150);
const INSTALL: Duration = Duration::from_secs(3600);
/// What QEMU's WAV file is recorded in.
const RATE: f64 = 44_100.0;

/// Where Arch and Ubuntu keep OVMF: the program and the empty variables.
const FIRMWARE: [(&str, &str); 2] = [
    ("/usr/share/edk2/x64/OVMF_CODE.4m.fd", "/usr/share/edk2/x64/OVMF_VARS.4m.fd"),
    ("/usr/share/OVMF/OVMF_CODE_4M.fd", "/usr/share/OVMF/OVMF_VARS_4M.fd"),
];
/// The processor features CachyOS's x86-64-v3 packages need.
const V3: [&str; 9] = ["avx", "avx2", "bmi1", "bmi2", "f16c", "fma", "abm", "movbe", "xsave"];

pub struct Vm {
    /// Sockets, the plan, the sound; and what stays: the pictures, and what the guest wrote on its console, a file for each start.
    work: PathBuf,
    pictures: PathBuf,
    firmware: (PathBuf, PathBuf),
    running: Option<Child>,
    starts: u32,
    /// The last picture of each name since the last start.
    shown: HashMap<String, screen::Picture>,
}

/// What the guest wrote on its console in this start of the VM.
fn console(work: &Path, start: u32) -> PathBuf {
    work.join(format!("console-{start}.log"))
}

/// A program of this computer's, with nothing of its environment and nothing to read.
fn bare(program: &str) -> Command {
    let mut c = Command::new(program);
    c.env_clear().env("PATH", PATH).stdin(Stdio::null());
    c
}

fn computer(e: impl ToString) -> Trouble {
    Trouble::Computer(e.to_string())
}

/// Why this computer cannot run the VM.
fn unfit(cpuinfo: &str, kvm: std::io::Result<fs::File>) -> Option<String> {
    if let Err(e) = kvm {
        return Some(format!("no KVM here: {e}"));
    }
    let flags: Vec<&str> = cpuinfo.lines().find(|l| l.starts_with("flags")).unwrap_or_default().split_whitespace().collect();
    let missing: Vec<&str> = V3.into_iter().filter(|f| !flags.contains(f)).collect();
    (!missing.is_empty()).then(|| format!("the processor is too old for the packages: no {}", missing.join(", ")))
}

impl Vm {
    pub fn new(work: &Path, pictures: &Path) -> Result<Vm, Trouble> {
        let kvm = fs::OpenOptions::new().read(true).write(true).open("/dev/kvm");
        if let Some(why) = unfit(&fs::read_to_string("/proc/cpuinfo").unwrap_or_default(), kvm) {
            return Err(Trouble::Computer(why));
        }
        let (code, vars) =
            FIRMWARE.iter().find(|(c, v)| Path::new(c).is_file() && Path::new(v).is_file()).ok_or_else(|| computer("no OVMF here"))?;
        // a socket's path may have 107 characters
        if work.as_os_str().len() > 80 {
            return Err(computer("the work folder's path is too long for QEMU's sockets"));
        }
        for d in [work, pictures] {
            fs::create_dir_all(d).map_err(|e| computer(format!("{}: {e}", d.display())))?;
        }
        // (the last check's)
        let consoles = (1..).map(|n| console(work, n)).take_while(|p| p.exists());
        let shots = fs::read_dir(pictures).map_err(computer)?.flatten().map(|f| f.path()).filter(|p| p.extension() == Some("png".as_ref()));
        for old in consoles.chain(shots) {
            fs::remove_file(&old).map_err(|e| computer(format!("{}: {e}", old.display())))?;
        }
        Ok(Vm {
            work: work.into(),
            pictures: pictures.into(),
            firmware: (code.into(), vars.into()),
            running: None,
            starts: 0,
            shown: HashMap::new(),
        })
    }

    fn at(&self, name: &str) -> PathBuf {
        self.work.join(name)
    }

    fn arguments(&self, disk: &Disk, iso: Option<&Path>) -> Vec<OsString> {
        let mut a: Vec<OsString> = Vec::new();
        let mut add = |s: String| a.push(s.into());
        let file = |p: &Path| p.display().to_string().replace(',', ",,");
        let smp = std::thread::available_parallelism().map_or(2, |n| n.get().min(6));
        for s in ["-enable-kvm", "-cpu", "host", "-m", "6G", "-machine", "q35", "-display", "none", "-nodefaults"] {
            add(s.into());
        }
        let mut two = |k: &str, v: String| {
            add(k.into());
            add(v);
        };
        two("-smp", smp.to_string());
        two("-name", "labyrinth-daily-check".into());
        // after a hibernation or a long stop the chipset's watchdog must not restart the VM
        two("-global", "ICH9-LPC.noreboot=true".into());
        two("-drive", format!("if=pflash,format=raw,readonly=on,file={}", file(&self.firmware.0)));
        two("-drive", format!("if=pflash,format=raw,file={}", file(&disk.vars)));
        two("-drive", format!("if=none,id=disk,format=qcow2,discard=unmap,cache=writeback,file={}", file(&disk.image)));
        two("-device", "virtio-blk-pci,drive=disk".into());
        two("-device", "virtio-vga,xres=1920,yres=1080".into());
        two("-device", "qemu-xhci".into());
        two("-device", "usb-kbd".into());
        two("-device", "usb-tablet".into());
        two("-nic", "user,model=virtio-net-pci".into());
        two("-audiodev", format!("wav,id=sound,out.frequency={RATE},path={}", file(&self.at("sound.wav"))));
        two("-device", "ich9-intel-hda".into());
        two("-device", "hda-output,audiodev=sound".into());
        two("-qmp", format!("unix:{},server=on,wait=off", file(&self.at("qmp"))));
        two("-serial", format!("file:{}", file(&console(&self.work, self.starts))));
        two("-device", "virtio-serial-pci".into());
        two("-chardev", format!("socket,id=shell,server=on,wait=off,path={}", file(&self.at("shell"))));
        two("-device", "virtserialport,chardev=shell,name=daily-check.shell".into());
        if let Some(iso) = iso {
            two("-drive", format!("if=none,id=cd,media=cdrom,readonly=on,file={}", file(iso)));
            two("-device", "ide-cd,drive=cd,bootindex=0".into());
            two("-drive", format!("if=none,id=plan,format=raw,readonly=on,file={}", file(&self.at("plan.img"))));
            two("-device", "virtio-blk-pci,drive=plan,serial=yggdrasil-plan".into());
            // the live system takes the shell from the firmware; the unattended install is started through it
            two("-smbios", "type=11,value=io.systemd.boot.kernel-cmdline-extra=yggdrasil.install=unattended".into());
            two("-smbios", credential("systemd.extra-unit.daily-check-shell.service", SHELL_UNIT));
            two("-smbios", credential("systemd.unit-dropin.basic.target", "[Unit]\nWants=daily-check-shell.service\n"));
        }
        a
    }

    fn launch(&mut self, disk: &Disk, iso: Option<&Path>) -> Result<(), Trouble> {
        self.end();
        self.shown.clear();
        self.starts += 1;
        for f in ["qmp", "shell", "sound.wav"] {
            let _ = fs::remove_file(self.at(f));
        }
        let log = fs::File::create(self.at("qemu.log")).map_err(computer)?;
        // (it ends with this program, however that ends)
        let child = bare("setpriv")
            .args(["--pdeathsig", "KILL", "qemu-system-x86_64"])
            .args(self.arguments(disk, iso))
            .stdout(log.try_clone().map_err(computer)?)
            .stderr(log)
            .spawn()
            .map_err(|e| computer(format!("QEMU does not start: {e}")))?;
        self.running = Some(child);
        self.up(START)
    }

    /// Whether QEMU still runs; what it said when it does not.
    fn runs(&mut self) -> Result<(), Trouble> {
        match self.running.as_mut().map(Child::try_wait) {
            Some(Ok(None)) => Ok(()),
            _ => {
                let said = fs::read_to_string(self.at("qemu.log")).unwrap_or_default();
                Err(computer(format!("QEMU ended: {}", said.trim())))
            }
        }
    }

    /// Waits until the shell answers.
    fn up(&mut self, limit: Duration) -> Result<(), Trouble> {
        let end = Instant::now() + limit;
        loop {
            self.runs()?;
            if ask(&self.at("shell"), "echo up", Duration::from_secs(3)).is_ok_and(|s| s.text == "up\n") {
                return Ok(());
            }
            if Instant::now() > end {
                self.picture(&format!("does-not-start-{}", self.starts));
                return Err(self.blame(format!("the system did not come up within {} s", limit.as_secs())));
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    }

    /// The screen now, kept as NAME.png; None when QEMU gives none.
    fn picture(&mut self, name: &str) -> Option<screen::Picture> {
        let ppm = self.at("screen.ppm");
        let mut q = Qmp::open(&self.at("qmp")).ok()?;
        let png = self.pictures.join(format!("{name}.png"));
        q.ask("screendump", serde_json::json!({"filename": png, "format": "png"})).ok()?;
        q.ask("screendump", serde_json::json!({"filename": ppm})).ok()?;
        let read = fs::read(&ppm).ok().and_then(|b| screen::read(&b).ok());
        let _ = fs::remove_file(ppm);
        read
    }

    /// Looks until the picture is as it should be, for up to `limit`.
    fn shows(
        &mut self,
        name: &str,
        limit: Duration,
        right: impl Fn(&HashMap<String, screen::Picture>, &screen::Picture) -> bool,
    ) -> Result<bool, Trouble> {
        let end = Instant::now() + limit;
        loop {
            self.runs()?;
            let picture = self.picture(name);
            let is = picture.as_ref().is_some_and(|p| right(&self.shown, p));
            if is || Instant::now() > end {
                // (none at all is not a dark screen)
                let picture = picture.ok_or_else(|| computer("QEMU gives no picture of the screen"))?;
                self.shown.insert(name.into(), picture);
                return Ok(is);
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    }

    fn end(&mut self) {
        if let Some(mut child) = self.running.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn qemu_img(&self, args: &[&std::ffi::OsStr]) -> Result<(), Trouble> {
        let o = bare("qemu-img").args(args).output().map_err(computer)?;
        if o.status.success() {
            Ok(())
        } else {
            Err(computer(format!("qemu-img: {}", String::from_utf8_lossy(&o.stderr).trim())))
        }
    }

    /// Whose fault an answer is that did not come. QEMU's when it has ended, which shows a moment after its sockets have closed, or when
    /// it has paused the VM: no room for the disk, or a fault of KVM's.
    fn blame(&mut self, said: String) -> Trouble {
        for _ in 0..20 {
            if let Err(t) = self.runs() {
                return t;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let state = Qmp::open(&self.at("qmp")).and_then(|mut q| q.ask("query-status", serde_json::json!({})));
        match state.as_ref().map(|s| s["status"].as_str().unwrap_or("?")) {
            Ok("running" | "shutdown") => Trouble::Guest(said),
            Ok(paused) => Trouble::Computer(format!("QEMU has stopped the VM: {paused}")),
            Err(e) => Trouble::Computer(e.clone()),
        }
    }

    /// `from` becomes `to`, without the room that its files no longer need.
    fn convert(&self, how: &[&std::ffi::OsStr], from: &Disk, to: &Disk) -> Result<(), Trouble> {
        fs::copy(&from.vars, &to.vars).map_err(computer)?;
        let words = ["convert", "-O", "qcow2"].map(AsRef::as_ref);
        self.qemu_img(&[&words[..], how, &[from.image.as_ref(), to.image.as_ref()]].concat())
    }

    fn boot_id(&self) -> R<String> {
        ask(&self.at("shell"), "cat /proc/sys/kernel/random/boot_id", Duration::from_secs(5)).map(|s| s.text)
    }
}

fn credential(name: &str, text: &str) -> String {
    format!("type=11,value=io.systemd.credential.binary:{name}={}", encode(text.as_bytes()))
}

impl Drop for Vm {
    fn drop(&mut self) {
        self.end();
    }
}

impl Guest for Vm {
    fn install(&mut self, iso: &Path, disk: &Disk) -> Result<(), Trouble> {
        let _ = fs::remove_file(&disk.image);
        self.qemu_img(&["create".as_ref(), "-q".as_ref(), "-f".as_ref(), "qcow2".as_ref(), disk.image.as_ref(), "60G".as_ref()])?;
        fs::copy(&self.firmware.1, &disk.vars).map_err(computer)?;
        // the plan, then zero bytes
        let mut plan = PLAN.as_bytes().to_vec();
        plan.resize(1 << 20, 0);
        fs::write(self.at("plan.img"), plan).map_err(computer)?;
        self.launch(disk, Some(iso))?;
        let done = (|| {
            self.ask("systemctl start --no-block yggdrasil-install-unattended", Duration::from_secs(60))?;
            let end = Instant::now() + INSTALL;
            loop {
                std::thread::sleep(Duration::from_secs(5));
                let said = self.ask("journalctl -b -u yggdrasil-install-unattended -o cat --no-pager", Duration::from_secs(60))?.text;
                if let Some(line) = said.lines().find(|l| l.starts_with("ERROR")) {
                    return Err(Trouble::Guest(format!("the install stopped: {line}")));
                }
                if said.lines().any(|l| l.starts_with("DONE")) {
                    break;
                }
                if Instant::now() > end {
                    return Err(Trouble::Guest("the install did not end".into()));
                }
            }
            let put = format!("UNIT={}\n{}", encode(SHELL_UNIT.as_bytes()), include_str!("guest/put-shell.sh"));
            match self.ask(&put, Duration::from_secs(120))? {
                Said { code: 0, .. } => Ok(()),
                said => Err(Trouble::Guest(format!("the shell did not get onto the new system: {}", said.text))),
            }
        })();
        done.and(self.stop())
    }

    fn fork(&mut self, from: &Disk, to: &Disk) -> Result<(), Trouble> {
        let _ = fs::remove_file(&to.image);
        fs::copy(&from.vars, &to.vars).map_err(computer)?;
        let back = fs::canonicalize(&from.image).map_err(|e| computer(format!("{}: {e}", from.image.display())))?;
        let words = ["create", "-q", "-f", "qcow2", "-F", "qcow2", "-b"].map(AsRef::as_ref);
        self.qemu_img(&[&words[..], &[back.as_ref(), to.image.as_ref()]].concat())
    }

    fn whole(&mut self, from: &Disk, to: &Disk) -> Result<(), Trouble> {
        self.convert(&[], from, to)
    }

    fn layer(&mut self, from: &Disk, base: &Disk, to: &Disk) -> Result<(), Trouble> {
        let base = fs::canonicalize(&base.image).map_err(|e| computer(format!("{}: {e}", base.image.display())))?;
        // (compares what lies between them with the base, and takes over what differs)
        let words = ["rebase", "-q", "-F", "qcow2", "-b"].map(AsRef::as_ref);
        self.qemu_img(&[&words[..], &[base.as_ref(), from.image.as_ref()]].concat())?;
        self.convert(&["-F".as_ref(), "qcow2".as_ref(), "-B".as_ref(), base.as_ref()], from, to)
    }

    fn start(&mut self, disk: &Disk) -> Result<(), Trouble> {
        self.launch(disk, None)
    }

    fn restart(&mut self) -> Result<(), Trouble> {
        let was = self.boot_id().map_err(|e| self.blame(e))?;
        // (its answer may not come: the system goes down)
        let _ = ask(&self.at("shell"), "systemctl --no-block reboot", Duration::from_secs(10));
        let end = Instant::now() + START;
        while !self.boot_id().is_ok_and(|now| now != was) {
            self.runs()?;
            if Instant::now() > end {
                self.picture(&format!("does-not-restart-{}", self.starts));
                return Err(self.blame(format!("the system did not come back within {} s", START.as_secs())));
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        Ok(())
    }

    fn stop(&mut self) -> Result<(), Trouble> {
        if self.running.is_none() {
            return Ok(());
        }
        let _ = ask(&self.at("shell"), "systemctl --no-block poweroff", Duration::from_secs(10));
        let end = Instant::now() + STOP;
        while self.runs().is_ok() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(500));
        }
        let hung = self.runs().is_ok().then(|| self.blame(format!("the system did not switch off within {} s", STOP.as_secs())));
        self.end();
        hung.map_or(Ok(()), Err)
    }

    fn ask(&mut self, script: &str, limit: Duration) -> Result<Said, Trouble> {
        ask(&self.at("shell"), script, limit).map_err(|e| {
            self.picture(&format!("no-answer-{}", self.starts));
            self.blame(e)
        })
    }

    fn type_text(&mut self, text: &str) -> Result<(), Trouble> {
        Qmp::open(&self.at("qmp")).and_then(|mut q| q.type_text(text)).map_err(computer)
    }

    fn screen(&mut self, name: &str, limit: Duration) -> Result<bool, Trouble> {
        self.shows(name, limit, |_, p| p.shows_something())
    }

    fn screen_beside(&mut self, name: &str, other: &str, same: bool, limit: Duration) -> Result<bool, Trouble> {
        self.shows(name, limit, |shown, p| p.shows_something() && shown.get(other).is_some_and(|o| p.differs(o) != same))
    }

    fn online(&mut self) -> bool {
        bare("bash").args(["-c", NETWORK]).status().is_ok_and(|s| s.success())
    }

    fn heard_the_tone(&mut self) -> bool {
        fs::read(self.at("sound.wav")).is_ok_and(|wav| sound::has_tone(&wav, RATE))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_computer_that_cannot_do_it() {
        let null = || fs::File::open("/dev/null");
        let new = format!("model name : x\nflags\t\t: fpu {}\n", V3.join(" "));
        assert_eq!(unfit(&new, null()), None);
        assert!(unfit(&new, fs::File::open("/nowhere/kvm")).unwrap().contains("no KVM"));
        assert!(unfit(&new.replace("avx2", ""), null()).unwrap().ends_with("no avx2"));
        assert!(unfit("", null()).is_some());
    }

    #[test]
    fn programs_get_nothing_of_the_environment() {
        assert!(std::env::vars_os().count() > 1, "there is something to keep back");
        let seen = bare("env").output().unwrap().stdout;
        assert_eq!(String::from_utf8(seen).unwrap(), format!("PATH={PATH}\n"));
        let own = include_str!("vm.rs").split("#[cfg(test)]").next().unwrap();
        assert_eq!(own.matches("Command::new(").count(), 1, "every program is started through `bare`");
    }

    /// With the real qemu-img, where there is one: the layer has what was written since the base, also what lies between, and is small.
    #[test]
    fn a_layer_has_what_the_base_has_not() {
        if !["/usr/bin/qemu-img", "/usr/bin/qemu-io"].iter().all(|p| Path::new(p).exists()) {
            eprintln!("skipped: no qemu-img and qemu-io here");
            return;
        }
        let work = std::env::temp_dir().join(format!("daily-layer-{}", std::process::id()));
        fs::create_dir_all(&work).unwrap();
        let mut vm = Vm {
            work: work.clone(),
            pictures: work.clone(),
            firmware: ("/x".into(), "/x".into()),
            running: None,
            starts: 0,
            shown: HashMap::new(),
        };
        let [base, old, day, first, kept] = ["base", "old", "day", "first", "kept"].map(|n| Disk::named(&work, n));
        let io = |d: &Disk, does: &[&str]| -> bool {
            let words = does.iter().flat_map(|c| ["-c", c]);
            let o = bare("qemu-io").args(["-f", "qcow2"]).args(words).arg(&d.image).output().unwrap();
            o.status.success() && !String::from_utf8_lossy(&o.stdout).contains("failed")
        };
        let words = ["create", "-q", "-f", "qcow2"].map(AsRef::as_ref);
        vm.qemu_img(&[&words[..], &[base.image.as_ref(), "64M".as_ref()]].concat()).unwrap();
        fs::write(&base.vars, "base").unwrap();
        assert!(io(&base, &["write -P 1 0 16M"]));
        // two days: the second stands on the first one's layer
        vm.fork(&base, &old).unwrap();
        assert!(io(&old, &["write -P 2 1M 1M"]));
        vm.layer(&old, &base, &first).unwrap();
        vm.fork(&first, &day).unwrap();
        fs::write(&day.vars, "day").unwrap();
        assert!(io(&day, &["write -P 3 4M 1M", "write -z 8M 1M"]));
        vm.layer(&day, &base, &kept).unwrap();
        for gone in [&day, &old, &first] {
            fs::remove_file(&gone.image).unwrap();
        }
        let there = ["read -P 1 0 1M", "read -P 2 1M 1M", "read -P 1 2M 2M", "read -P 3 4M 1M", "read -P 1 5M 3M", "read -P 0 8M 1M"];
        assert!(io(&kept, &there), "all of it is there");
        assert!(!io(&kept, &["read -P 1 4M 1M"]), "and qemu-io does say when it is not");
        assert_eq!(fs::read_to_string(&kept.vars).unwrap(), "day");
        assert!(fs::metadata(&kept.image).unwrap().len() < 4 << 20, "only what the base has not");
        assert!(io(&base, &["read -P 1 0 16M"]), "the base is as it was");
        fs::remove_dir_all(&work).unwrap();
    }

    #[test]
    fn the_vm_gets_nothing_of_the_computers() {
        let work = PathBuf::from("/w");
        let vm = Vm {
            work: work.clone(),
            pictures: work.clone(),
            firmware: ("/fw/code".into(), "/fw/vars".into()),
            running: None,
            starts: 1,
            shown: HashMap::new(),
        };
        let disk = Disk::named(&work, "d");
        let all = |iso: Option<&Path>| -> Vec<String> { vm.arguments(&disk, iso).into_iter().map(|a| a.into_string().unwrap()).collect() };
        let words = all(Some(Path::new("/i/a,b.iso")));
        for w in &words {
            for shared in ["virtfs", "fsdev", "9p", "virtiofs", "smb=", "hostfwd", "guestfwd", "vfio", "usb-host", "/dev/"] {
                assert!(!w.contains(shared), "{w}");
            }
            for file in w.split("file=").skip(1).chain(w.split("path=").skip(1)) {
                assert!(["/w/", "/fw/code", "/i/a,,b.iso"].iter().any(|ok| file.starts_with(ok)), "{w}");
            }
        }
        assert!(words.iter().any(|w| w.contains("kernel-cmdline-extra")));
        assert!(!all(None).iter().any(|w| w.contains("smbios") || w.contains("cdrom")), "the installed system starts by itself");
    }
}
