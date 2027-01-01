// labyrinth-grub-snapshots: the older versions in GRUB's snapshot menu start with a root that can be written to (see
// src/grub_snapshots.rs)
fn main() {
    std::process::exit(labyrinth_tools::grub_snapshots::main(&std::env::args().collect::<Vec<_>>()));
}
