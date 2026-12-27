#![expect(
    clippy::print_stderr,
    reason = "CLI binary writes diagnostics and status to stderr"
)]

use std::fmt::Write as _;
use std::io::{self, IsTerminal, Write as _};
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Result, bail};
use clap::{Parser, Subcommand};

use xpx::CheckOptions;
use xpx::diagnostic::{OutputFormat, format_diagnostics};
use xpx::registry::{RuleSet, all_rules};

const EXIT_OK: u8 = 0;
const EXIT_FINDINGS: u8 = 1;
const EXIT_ERROR: u8 = 2;

#[derive(Debug, Parser)]
#[command(name = "xpx", version, about = "Fast native Python analyzer")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Parse and check Python files
    Check {
        /// Files or directories to check
        #[arg(default_value = ".")]
        paths: Vec<PathBuf>,

        /// Apply safe autofixes in place
        #[arg(long)]
        fix: bool,

        /// Include unsafe autofixes when `--fix` is set
        #[arg(long)]
        unsafe_fixes: bool,

        /// Select specific packs or rules (repeatable or comma-separated)
        #[arg(long, value_delimiter = ',')]
        select: Vec<String>,

        /// Ignore specific packs or rules (repeatable or comma-separated)
        #[arg(long, value_delimiter = ',')]
        ignore: Vec<String>,

        /// Output format
        #[arg(long, value_enum, default_value_t = OutputFormat::Pretty)]
        format: OutputFormat,
    },
    /// List registered rules
    Rules,
}

fn write_stdout(text: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    match out.write_all(text.as_bytes()) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Err(err) => Err(err),
    }
}

fn should_style_stdout() -> bool {
    io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none()
}

fn run(cli: Cli) -> Result<ExitCode> {
    match cli.command {
        Command::Check {
            paths,
            fix,
            unsafe_fixes,
            select,
            ignore,
            format,
        } => {
            if unsafe_fixes && !fix {
                bail!("`--unsafe-fixes` requires `--fix`");
            }
            let rule_set = RuleSet::from_selectors(&select, &ignore)?;
            let options = CheckOptions {
                rule_set,
                fix,
                unsafe_fixes,
                capture_sources: format == OutputFormat::Pretty,
            };
            let summary = xpx::check_paths(&paths, &options)?;

            if format != OutputFormat::Json {
                for warning in &summary.fix_warnings {
                    eprintln!("warning: {warning}");
                }
                for err in &summary.io_errors {
                    eprintln!("{}: io error: {}", err.path.display(), err.message);
                }
                for err in &summary.syntax_errors {
                    eprintln!(
                        "{}:{}:{}: syntax error: {}",
                        err.path.display(),
                        err.location.line.get(),
                        err.location.column.get(),
                        err.message
                    );
                }
            }

            let rendered = format_diagnostics(
                &summary.diagnostics,
                &summary.syntax_errors,
                &summary.io_errors,
                &summary.sources,
                format,
                should_style_stdout(),
            );
            if !rendered.is_empty() {
                write_stdout(&rendered)?;
            }

            if format != OutputFormat::Json {
                if summary.fixes_applied > 0 {
                    eprintln!("Fixed {} issue(s).", summary.fixes_applied);
                }
                let findings = summary.syntax_errors.len() + summary.diagnostics.len();
                if findings == 0 && summary.io_errors.is_empty() {
                    eprintln!("Checked {} Python files.", summary.files_checked);
                } else {
                    eprintln!(
                        "Checked {} Python files; found {} issue(s) and {} IO error(s).",
                        summary.files_checked,
                        findings,
                        summary.io_errors.len()
                    );
                }
            }

            if !summary.io_errors.is_empty() {
                Ok(ExitCode::from(EXIT_ERROR))
            } else if !summary.syntax_errors.is_empty() || !summary.diagnostics.is_empty() {
                Ok(ExitCode::from(EXIT_FINDINGS))
            } else {
                Ok(ExitCode::from(EXIT_OK))
            }
        }
        Command::Rules => {
            let mut out = String::new();
            for rule in all_rules() {
                let _ = writeln!(
                    out,
                    "{:<40} {:<7} {:<6} {}",
                    rule.id,
                    format!("{:?}", rule.severity).to_lowercase(),
                    format!("{:?}", rule.fix_safety).to_lowercase(),
                    rule.summary
                );
            }
            write_stdout(&out)?;
            Ok(ExitCode::from(EXIT_OK))
        }
    }
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("error: {err:#}");
            ExitCode::from(EXIT_ERROR)
        }
    }
}
