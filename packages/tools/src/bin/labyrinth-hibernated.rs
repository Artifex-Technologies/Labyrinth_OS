// labyrinth-hibernated: whether writing to a disk would damage a hibernated system (see src/hibernated.rs)
fn main() {
    std::process::exit(labyrinth_tools::hibernated::main(&labyrinth_tools::py::args()[1..]));
}
