// labyrinth-snapshot: snapper's snapshots from before and after each change of the packages (see src/snapshot.rs)
fn main() {
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    std::process::exit(labyrinth_tools::snapshot::main(&args));
}
