// labyrinth-kernel-modules: the running kernel's modules kept until the restart when an update replaces that kernel, run by the
// package's pacman hooks and at a start (see src/kernel_modules.rs)
fn main() {
    std::process::exit(labyrinth_tools::kernel_modules::main(&labyrinth_tools::py::args()));
}
