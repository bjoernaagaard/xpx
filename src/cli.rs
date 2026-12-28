use std::fmt::Write as _;
use std::io::{self, IsTerminal, Write as _};
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Result, bail};
use clap::{Args, Parser, Subcommand, ValueEnum};

use xpx::CheckOptions;
use xpx::diagnostic::{OutputFormat, format_diagnostics};
use xpx::registry::{RuleSet, Severity, all_rules};

pub const EXIT_OK: u8 = 0;
pub const EXIT_FINDINGS: u8 = 1;
pub const EXIT_ERROR: u8 = 2;

#[derive(Debug, Parser)]
#[command(name = "xpx", version, about = "Fast native Python analyzer")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Parse and check Python files
    Check(CheckArgs),
    /// List registered rules
    Rules,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum FailOn {
    Error,
    Warning,
    Info,
    Hint,
    Never,
}

impl FailOn {
    #[inline]
    #[must_use]
    pub const fn threshold(self) -> Option<Severity> {
        match self {
            Self::Error => Some(Severity::Error),
            Self::Warning => Some(Severity::Warning),
            Self::Info => Some(Severity::Info),
            Self::Hint => Some(Severity::Hint),
            Self::Never => None,
        }
    }

    #[inline]
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Info => "info",
            Self::Hint => "hint",
            Self::Never => "never",
        }
    }

    #[inline]
    #[must_use]
    pub const fn from_severity(severity: Severity) -> Self {
        match severity {
            Severity::Error => Self::Error,
            Severity::Warning => Self::Warning,
            Severity::Info => Self::Info,
            Severity::Hint => Self::Hint,
        }
    }

    #[inline]
    #[must_use]
    pub const fn matches(self, severity: Severity) -> bool {
        match self.threshold() {
            Some(min) => severity.meets(min),
            None => false,
        }
    }
}

#[derive(Debug, Args)]
pub struct CheckArgs {
    /// Files or directories to check
    #[arg(default_value = ".")]
    pub paths: Vec<PathBuf>,

    /// Apply safe autofixes in place
    #[arg(long)]
    pub fix: bool,

    /// Include unsafe autofixes when `--fix` is set
    #[arg(long)]
    pub unsafe_fixes: bool,

    /// Select specific packs or rules (repeatable or comma-separated)
    #[arg(long, value_delimiter = ',')]
    pub select: Vec<String>,

    /// Ignore specific packs or rules (repeatable or comma-separated)
    #[arg(long, value_delimiter = ',')]
    pub ignore: Vec<String>,

    /// Output format
    #[arg(long, value_enum, default_value_t = OutputFormat::Pretty)]
    pub format: OutputFormat,

    /// Minimum diagnostic severity to report and autofix
    #[arg(long, value_enum, default_value_t = Severity::Hint)]
    pub min_severity: Severity,

    /// Minimum remaining diagnostic severity that causes exit code 1 (defaults to `--min-severity`)
    #[arg(long, value_enum)]
    pub fail_on: Option<FailOn>,

    /// Exit with code 0 even when diagnostics remain (equivalent to `--fail-on never`)
    #[arg(long, conflicts_with = "fail_on")]
    pub exit_zero: bool,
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

pub fn resolve_fail_on(args: &CheckArgs) -> Result<FailOn> {
    if args.exit_zero {
        return Ok(FailOn::Never);
    }
    match args.fail_on {
        None => Ok(FailOn::from_severity(args.min_severity)),
        Some(fail_on) => {
            if let Some(threshold) = fail_on.threshold()
                && !threshold.meets(args.min_severity)
            {
                bail!(
                    "`--fail-on {}` cannot be less severe than `--min-severity {}`",
                    fail_on.as_str(),
                    args.min_severity.as_str(),
                );
            }
            Ok(fail_on)
        }
    }
}

pub fn run(cli: &Cli) -> Result<ExitCode> {
    match &cli.command {
        Command::Check(args) => run_check(args),
        Command::Rules => run_rules(),
    }
}

pub fn run_check(args: &CheckArgs) -> Result<ExitCode> {
    if args.unsafe_fixes && !args.fix {
        bail!("`--unsafe-fixes` requires `--fix`");
    }
    let fail_on = resolve_fail_on(args)?;
    let rule_set = RuleSet::from_selectors(&args.select, &args.ignore)?;
    let options = CheckOptions {
        rule_set,
        min_severity: args.min_severity,
        fix: args.fix,
        unsafe_fixes: args.unsafe_fixes,
        capture_sources: args.format == OutputFormat::Pretty,
    };
    let summary = xpx::check_paths(&args.paths, &options)?;

    if args.format != OutputFormat::Json {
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

    let rendered = format_diagnostics(&summary, args.format, should_style_stdout());
    if !rendered.is_empty() {
        write_stdout(&rendered)?;
    }

    if args.format != OutputFormat::Json {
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

    let has_failing_diagnostic = summary
        .diagnostics
        .iter()
        .any(|diag| fail_on.matches(diag.severity));

    if !summary.io_errors.is_empty() {
        Ok(ExitCode::from(EXIT_ERROR))
    } else if !summary.syntax_errors.is_empty() || has_failing_diagnostic {
        Ok(ExitCode::from(EXIT_FINDINGS))
    } else {
        Ok(ExitCode::from(EXIT_OK))
    }
}

fn run_rules() -> Result<ExitCode> {
    let mut out = String::new();
    for rule in all_rules() {
        let _ = writeln!(
            out,
            "{:<40} {:<7} {:<6} {}",
            rule.id,
            rule.severity.as_str(),
            format!("{:?}", rule.fix_safety).to_lowercase(),
            rule.summary
        );
    }
    write_stdout(&out)?;
    Ok(ExitCode::from(EXIT_OK))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_check(args: &[&str]) -> Result<CheckArgs, clap::Error> {
        let mut argv = vec!["xpx", "check"];
        argv.extend_from_slice(args);
        let cli = Cli::try_parse_from(argv)?;
        match cli.command {
            Command::Check(check) => Ok(check),
            Command::Rules => unreachable!("parsed check subcommand"),
        }
    }

    #[test]
    fn resolve_fail_on_defaults_and_validations() {
        let default_args = parse_check(&[]).expect("default check parses");
        assert_eq!(default_args.min_severity, Severity::Hint);
        assert_eq!(resolve_fail_on(&default_args).expect("ok"), FailOn::Hint);

        let min_warn = parse_check(&["--min-severity", "warning"]).expect("parses");
        assert_eq!(resolve_fail_on(&min_warn).expect("ok"), FailOn::Warning);

        let advisory =
            parse_check(&["--min-severity", "info", "--fail-on", "warning"]).expect("parses");
        assert_eq!(resolve_fail_on(&advisory).expect("ok"), FailOn::Warning);

        let exit_zero = parse_check(&["--min-severity", "error", "--exit-zero"]).expect("parses");
        assert_eq!(resolve_fail_on(&exit_zero).expect("ok"), FailOn::Never);

        let fail_never =
            parse_check(&["--min-severity", "error", "--fail-on", "never"]).expect("parses");
        assert_eq!(resolve_fail_on(&fail_never).expect("ok"), FailOn::Never);

        let invalid =
            parse_check(&["--min-severity", "error", "--fail-on", "warning"]).expect("parses");
        assert!(resolve_fail_on(&invalid).is_err());

        assert!(parse_check(&["--exit-zero", "--fail-on", "warning"]).is_err());
        assert!(parse_check(&["--exit-zero", "--fail-on", "never"]).is_err());
    }
}
