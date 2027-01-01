//! Labyrinth OS's own programs in Rust, replacing the Python scripts of the same names (profile/airootfs/usr/local/bin) with the
//! same interface: arguments, output, files, environment variables and exit codes. Each module says what it is and where it is
//! not 1:1. Where a script would have stopped with a traceback (exit code 1), the Rust one stops too, with exit code 1 and one
//! line on standard error.
//!
//!   scan        labyrinth-scan-downloads    the malware scan of new files (always on: labyrinth-scan-watch.service)
//!   quarantine  labyrinth-quarantine        its quarantine and the way back
//!   appnet      labyrinth-appnet            per-app network rules (nftables)
//!   appnet_ask  labyrinth-appnet-ask        the ask mode's questions (always on: a root service)
//!   ask_agent   labyrinth-appnet-ask-agent  the ask mode's notifications (always on: a user service)
//!   lookalike   (shared with Heimdall and Yggdrasil) names that imitate others: mixed alphabets, look-alike letters
//!   launch      labyrinth-launch            the app launcher (dock, start menu, Settings)
//!   apps        labyrinth-apps              the optional software (Agora, the first login)
//!   selfcheck   labyrinth-selfcheck         is the desktop in a sane state (after an upgrade)
//!   ipconfig    ipconfig                    Windows' ipconfig from ip and NetworkManager
//!   playall     steam_playall               Steam Play for all titles in Steam's config.vdf (labyrinth-gaming setup)
//!   first_components  labyrinth-first-components  the optional parts chosen in the installer, at the first login
//!   agent       labyrinth-agent             the engineering agent's root actions, each checked (the gate sudo lets it run)
//!   agent_rec   labyrinth-agent-rec         the recorder of the agent's root sessions (what sudo lets its account run)
//!
//! The shell scripts' ports (sh: what they share):
//!   rollback         labyrinth-rollback            the whole system back to a snapshot, and back again
//!   rescue           labyrinth-rescue              a system that no longer starts put right from the USB stick (new, LAB-12)
//!   bootfinish       labyrinth-install-bootfinish  the installer's last step in the installed system
//!   install_cleanup  labyrinth-install-cleanup     the live medium's pieces out of the installed system, a preset for each kernel
//!   agent_setup      labyrinth-agent-setup         the engineering agent's own account and its sudo rules
//!   agent_window     labyrinth-agent-window        the owner opens the agent's broad root commands for some hours
//!   ecosystem        labyrinth-ecosystem-setup     Ollama, Sarina, Heimdall and Limbo wired up together
//!   hardware         labyrinth-hardware-setup      only the drivers and device tools this computer needs
//!   stable_driver    labyrinth-stable-driver       the stable 32-bit graphics driver instead of a development version, after a yes
//!   security_setting labyrinth-security-setting    the security settings Settings asks for
//!   gaming           labyrinth-gaming              are Steam and Proton installed and working
//!   sarina           labyrinth-sarina              Sarina with a model server behind her
//!   sarina_setting   labyrinth-sarina-setting      Sarina's settings for Settings > Sarina
//!   sarina_small     labyrinth-sarina-reflect, -warm, -rest, -voice-setup
//!   sarina_voice     labyrinth-sarina-ask, labyrinth-sarina-speak   a spoken question, and the answer said aloud
//!   rea              labyrinth-rea, labyrinth-rea-setup   REA in a sandbox, and its installation
//!   small            labyrinth-claude-code, labyrinth-install, labyrinth-notify-activate
//!   os_release       labyrinth-os-release          the system version in /etc/os-release (from the package's scriptlet)
//!   package_hold     labyrinth-package-hold        no restart, shutdown or sleep while pacman changes packages (hook, service)
//!   update_end       (labyrinth-package-hold's)     whether the installed kernels can start and pacman came to its end
//!   unfinished       (labyrinth-package-hold's)     which packages an update was cut short with, over a restart
//!   snapshot         labyrinth-snapshot            snapper's snapshots from before and after each change of the packages (hooks)
//!   etc_refresh      labyrinth-etc-refresh         files in /etc that our image wrote over another package's, brought up to date (hook)
//!   bt_privacy       labyrinth-bluetooth-privacy   Bluetooth address privacy on in BlueZ's main.conf (scriptlet and hook)
//!   fwupd_secure_boot labyrinth-fwupd-secure-boot  fwupd's EFI program signed with the Secure Boot keys (pacman hooks)
//!   boot_keeper      labyrinth-boot-keeper, labyrinth-boot-generator   the boot menu's older versions on systemd-boot, the
//!                    guard of a hibernated system, /boot read-only in an older version, and no start that waits for a
//!                    file check of /boot without an end
//!                    With it labyrinth-start-once, a restore point started at the next start and only then (pkexec, for Settings)
//!   kernel_modules   labyrinth-kernel-modules      the running kernel's modules kept until the restart when an update
//!                    replaces that kernel (pacman hooks and a system unit)
//!   hibernated       labyrinth-hibernated          whether writing to a disk would damage a hibernated system (pkexec, for Minos)
//!   hibernation      (shared) a hibernated system's image, looked for before the rollback, the rescue, an older version or the
//!                    desktop changes a system
//!   boot             (shared) a systemd-boot system's boot files: the loader, the command line, the presets, unified kernel
//!                    images with their own PE writer, signing

pub mod agent;
pub mod agent_rec;
pub mod agent_setup;
pub mod agent_window;
pub mod appnet;
pub mod appnet_ask;
pub mod apps;
pub mod ask_agent;
pub mod boot;
pub mod boot_keeper;
pub mod bootfinish;
pub mod bt_privacy;
pub mod crypttab;
pub mod ecosystem;
pub mod etc_refresh;
pub mod first_components;
pub mod fwupd_secure_boot;
pub mod gaming;
pub mod gpu;
pub mod grub_snapshots;
pub mod hardware;
pub mod hibernated;
pub mod hibernation;
pub mod install_cleanup;
pub mod ipconfig;
pub mod kernel_modules;
pub mod launch;
pub mod lookalike;
pub mod os_release;
pub mod own_disk;
pub mod package_hold;
pub mod playall;
pub mod py;
pub mod pycompat;
pub mod pyre;
pub mod quarantine;
pub mod rea;
pub mod rescue;
pub mod rollback;
pub mod sarina;
pub mod sarina_setting;
pub mod sarina_small;
pub mod sarina_voice;
pub mod sbctl;
pub mod scan;
pub mod security_setting;
pub mod selfcheck;
pub mod sh;
pub mod small;
pub mod snapshot;
pub mod stable_driver;
pub mod unfinished;
pub mod update_end;

#[cfg(test)]
pub mod testutil;
