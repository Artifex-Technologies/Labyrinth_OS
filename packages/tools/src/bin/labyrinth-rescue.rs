// labyrinth-rescue: an installed system that no longer starts put right from the USB stick (see src/rescue.rs)
fn main() {
    std::process::exit(labyrinth_tools::rescue::main(&labyrinth_tools::py::args()));
}
