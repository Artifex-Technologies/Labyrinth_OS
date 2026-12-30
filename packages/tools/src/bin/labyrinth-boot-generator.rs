// labyrinth-boot-generator: a systemd generator; at every start, on every boot loader, a file check of /boot or the EFI partition that
// would not come to its end is left out; and in an older version started from the boot menu, the two are mounted read-only (see
// src/boot_keeper.rs, generator_main)
fn main() {
    std::process::exit(labyrinth_tools::boot_keeper::generator_main(&labyrinth_tools::py::args()));
}
