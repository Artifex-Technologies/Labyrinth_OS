//! What `labyrinth-gaming check` prints, as Sarina's check-up reads it (docs/CONTRACTS.md): with stand-ins for pacman and vulkaninfo.
mod common;
use common::*;

const GAMING: &str = env!("CARGO_BIN_EXE_labyrinth-gaming");

/// The check where pacman finds these packages; no Steam folder, no nvidia-smi.
fn check(installed: &str) -> (i32, String) {
    let d = TempDir::new();
    let bin = d.p("bin");
    std::fs::create_dir_all(&bin).unwrap();
    stub(&bin, "pacman", &format!("case \"$1 $2\" in {installed}) echo \"$2 1.0-1\";; *) exit 1;; esac"));
    stub(&bin, "vulkaninfo", "echo");
    let o = run(GAMING, &["check"], &[("PATH".into(), bin), ("HOME".into(), d.p("home"))]);
    (code(&o), out(&o))
}

#[test]
fn a_mark_for_each_item_and_the_result_last() {
    let (code, text) = check("'-Q '*");
    let mut lines: Vec<&str> = text.lines().collect();
    assert!(lines.pop().unwrap().starts_with("Result: "), "{text}");
    for l in lines.iter().filter(|l| l.starts_with(' ')) {
        assert!(["  [PASS] ", "  [WARN] ", "  [FAIL] ", "  (Steam is running)"].iter().any(|m| l.starts_with(m)), "{l:?}");
    }
    assert!(lines.contains(&"  [PASS] steam installed"), "{text}");
    assert!(lines.iter().any(|l| l.starts_with("  [WARN] Steam has not been run yet")), "{text}");
    assert_eq!(code == 1, text.contains("  [FAIL] "), "{text}");
}

#[test]
fn a_computer_without_steam_says_so_in_one_line() {
    let (code, text) = check("none");
    assert_eq!(code, 1);
    assert!(text.lines().any(|l| l == "  [FAIL] steam missing"), "{text}");
    assert!(text.lines().last().unwrap().starts_with("Result: "), "{text}");
}
