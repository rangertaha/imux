//! `imux dag`: what `imux dag` runs, as a program of its own (for
//! the crate's tests; imux is the one program installed).

fn main() -> std::process::ExitCode {
    imux_dag::cli::main(std::env::args_os())
}
