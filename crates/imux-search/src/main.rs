//! `imux search`: what `imux search` runs, as a program of its own (for
//! the crate's tests; imux is the one program installed).

fn main() -> std::process::ExitCode {
    imux_search::cli::main(std::env::args_os())
}
