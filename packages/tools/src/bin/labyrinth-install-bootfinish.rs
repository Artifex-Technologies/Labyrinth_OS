// labyrinth-install-bootfinish: the installer's last step, in the installed system, and hibernation set up later (see
// src/bootfinish.rs)
fn main() {
    std::process::exit(labyrinth_tools::bootfinish::main(&labyrinth_tools::py::args()));
}
