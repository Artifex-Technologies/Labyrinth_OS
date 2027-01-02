//! labyrinth-boot-keeper as snapper's plugin (LAB-169): the built program started through a link with the name the package
//! gives it in snapper's plugin folder, by its whole path as snapper starts it, with a stand-in for systemctl that writes down
//! what it was asked. Only the stand-ins are on the search path, so this computer's systemd is never asked.
mod common;
use common::*;

const KEEPER: &str = env!("CARGO_BIN_EXE_labyrinth-boot-keeper");
/// The link's name in snapper's plugin folder (boot_keeper.rs' PLUGIN)
const NAME: &str = "50-labyrinth-boot-keeper";
const START: &str = "systemctl start --no-block --no-ask-password labyrinth-boot-keeper.service";

/// snapper's call ARGS of the plugin, with systemctl exiting with EXIT (None: no systemctl on the search path): the
/// plugin's exit code, the commands it ran, and what it said on standard error.
fn call(args: &[&str], exit: Option<i32>) -> (i32, Vec<String>, String) {
    let d = TempDir::new();
    let bin = d.p("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let calls = d.p("calls");
    if let Some(exit) = exit {
        stub(&bin, "systemctl", &format!("echo \"systemctl $*\" >> {calls}\nexit {exit}"));
    }
    let plugins = d.p("plugins");
    std::fs::create_dir_all(&plugins).unwrap();
    let link = format!("{plugins}/{NAME}");
    std::os::unix::fs::symlink(KEEPER, &link).unwrap();
    // snapper passes its own environment with LC_ALL=C; PATH is set, so nothing outside the stand-ins' folder is searched
    let o = run(&link, args, &[("PATH".into(), bin), ("LC_ALL".into(), "C".into())]);
    (code(&o), read(&calls).lines().map(String::from).collect(), err(&o))
}

#[test]
fn snapper_s_call_through_the_link_starts_the_keeper_s_service() {
    for action in ["create-snapshot-post", "modify-snapshot-post", "delete-snapshot-post"] {
        let (exit, ran, said) = call(&[action, "/", "btrfs", "4"], Some(0));
        assert_eq!((exit, ran), (0, vec![START.to_string()]), "{action}: {said}");
    }
    // before a change, or another configuration: nothing
    for args in [&["delete-snapshot-pre", "/", "btrfs", "4"][..], &["delete-snapshot-post", "/home", "btrfs", "4"]] {
        let (exit, ran, said) = call(args, Some(0));
        assert_eq!((exit, ran), (0, vec![]), "{args:?}: {said}");
    }
}

#[test]
fn snapper_s_command_never_fails_for_the_plugin() {
    // systemd refused the start (a masked unit, no systemd to ask): snapper keeps the reason in its log
    let (exit, ran, said) = call(&["delete-snapshot-post", "/", "btrfs", "4"], Some(1));
    assert_eq!((exit, ran), (0, vec![START.to_string()]));
    assert!(said.contains("failed (exit code 1)"), "{said}");
    // no systemctl at all
    let (exit, ran, said) = call(&["delete-snapshot-post", "/", "btrfs", "4"], None);
    assert_eq!((exit, ran), (0, vec![]));
    assert!(said.contains("systemctl: command not found"), "{said}");
}

/// What systemd asks before the file check of a start (LAB-244): 1 only when the check did not come to its end, here since it says more than
/// any check that does. Whatever else is wrong is for systemd's own check.
#[test]
fn only_a_check_without_an_end_has_systemd_leave_its_own_out() {
    let look = |fsck: Option<&str>| {
        let d = TempDir::new();
        let (bin, asked) = (d.p("bin"), d.p("asked"));
        std::fs::create_dir_all(&bin).unwrap();
        if let Some(does) = fsck {
            stub(&bin, "fsck.fat", &format!("echo \"$*\" >> {asked}\n{does}"));
        }
        let o = run(KEEPER, &["look", "/dev/made-up"], &[("PATH".into(), bin)]);
        (code(&o), read(&asked), err(&o))
    };
    let (exit, asked, said) = look(Some("while :; do printf '%0100000d' 0; done"));
    assert_eq!((exit, asked.as_str()), (1, "-n /dev/made-up\n"), "{said}");
    assert!(said.contains("/dev/made-up: it didn't finish within a minute") && said.contains("USB stick"), "{said}");
    for ends in ["exit 0", "exit 1", "exit 2", "kill -9 $$"] {
        assert_eq!(look(Some(ends)), (0, "-n /dev/made-up\n".into(), String::new()), "{ends}");
    }
    assert_eq!(look(None).0, 0, "no fsck.fat");
}

/// mkinitcpio runs its post hooks after an image that somebody makes for himself too, and ends with an error when one of them does.
#[test]
fn an_image_that_a_person_makes_without_root_is_none_of_its_business() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let env = [("KERNELVERSION".to_string(), "7.3.9-1".to_string()), ("LC_ALL".into(), "C".into())];
    for args in [&["image", "/boot/vmlinuz-linux", "/tmp/my.img"][..], &["image", "", "/tmp/my.img", "/tmp/my.efi"]] {
        let o = run(KEEPER, args, &env);
        assert_eq!((code(&o), out(&o), err(&o)), (0, String::new(), String::new()), "{args:?}");
    }
    for args in [&["image"][..], &["image", "a"], &["image", "a", "b", "c", "d"], &["check", "now"]] {
        assert_eq!(code(&run(KEEPER, args, &env)), 2, "{args:?}");
    }
}
