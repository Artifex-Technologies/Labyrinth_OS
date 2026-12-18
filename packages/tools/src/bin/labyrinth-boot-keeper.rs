// labyrinth-boot-keeper: the boot menu's older versions on systemd-boot, and the guard of a hibernated system (see
// src/boot_keeper.rs)
fn main() {
    std::process::exit(labyrinth_tools::boot_keeper::main(&labyrinth_tools::py::args()));
}
