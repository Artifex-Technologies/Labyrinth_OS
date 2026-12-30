// labyrinth-fwupd-secure-boot: fwupd's EFI program signed with the Secure Boot keys, run by the package's pacman hooks
// (hooks/labyrinth-fwupd-secure-boot.hook, -remove.hook and 97-labyrinth-fwupd-signed-copy.hook; see src/fwupd_secure_boot.rs)
fn main() {
    std::process::exit(labyrinth_tools::fwupd_secure_boot::main(&labyrinth_tools::py::args()));
}
