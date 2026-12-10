//! `imux fleet`: what `imux fleet` runs, as a program of its own (for
//! the crate's tests; imux is the one program installed).

fn main() -> std::process::ExitCode {
    imux_fleet::cli::main(std::env::args_os())
}
