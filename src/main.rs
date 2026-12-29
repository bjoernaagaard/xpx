#![expect(
    clippy::print_stderr,
    reason = "CLI binary writes diagnostics and status to stderr"
)]

mod cli;
mod rule_docs;
mod server;

use std::process::ExitCode;

use clap::Parser;

fn main() -> ExitCode {
    match cli::run(&cli::Cli::parse()) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("error: {err:#}");
            ExitCode::from(cli::EXIT_ERROR)
        }
    }
}
