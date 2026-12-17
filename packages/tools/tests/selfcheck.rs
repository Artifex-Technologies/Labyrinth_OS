//! labyrinth-selfcheck run as a program: only its help, which returns before any check (the checks read the running system;
//! they are tested in src/selfcheck.rs).

use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_labyrinth-selfcheck");
const DOC: &str = include_str!("../src/doc/labyrinth-selfcheck.txt");

#[test]
fn help() {
    for a in ["-h", "--help"] {
        let o = Command::new(BIN).arg(a).env_clear().output().unwrap();
        assert_eq!(o.status.code(), Some(0));
        assert_eq!(String::from_utf8(o.stdout).unwrap(), DOC, "{a}: the help alone, no check");
    }
}
