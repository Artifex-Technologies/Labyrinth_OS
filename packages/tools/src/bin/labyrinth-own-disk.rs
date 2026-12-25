// labyrinth-own-disk: in a signed start-up image, whether the opened disk is this computer's own (see src/own_disk.rs)
fn main() {
    std::process::exit(labyrinth_tools::own_disk::main());
}
