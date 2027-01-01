// labyrinth-start-once: a restore point started at the next start and only then (see src/boot_keeper/once.rs)
fn main() {
    std::process::exit(labyrinth_tools::boot_keeper::once::main(&labyrinth_tools::py::args()[1..]));
}
