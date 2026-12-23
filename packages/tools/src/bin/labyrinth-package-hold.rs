// labyrinth-package-hold: no restart, shutdown or sleep while pacman changes packages (see src/package_hold.rs)
fn main() {
    std::process::exit(labyrinth_tools::package_hold::main(&labyrinth_tools::py::args()[1..]));
}
