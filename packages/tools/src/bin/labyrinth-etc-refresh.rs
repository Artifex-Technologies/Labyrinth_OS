// labyrinth-etc-refresh: files in /etc that our image wrote and nobody changed, brought up to date (see src/etc_refresh.rs)
fn main() {
    std::process::exit(labyrinth_tools::etc_refresh::main());
}
