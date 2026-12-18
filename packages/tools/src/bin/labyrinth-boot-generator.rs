// labyrinth-boot-generator: a systemd generator; in an older version started from the boot menu, /boot and /efi are mounted
// read-only (see src/boot_keeper.rs, generator_main)
fn main() {
    std::process::exit(labyrinth_tools::boot_keeper::generator_main(&labyrinth_tools::py::args()));
}
