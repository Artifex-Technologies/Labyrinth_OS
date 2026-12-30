// labyrinth-stable-driver: the stable 32-bit graphics driver in the place of a development version (see src/stable_driver.rs)
fn main() {
    std::process::exit(labyrinth_tools::stable_driver::main(&labyrinth_tools::py::args()));
}
