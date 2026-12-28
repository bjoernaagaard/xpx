use std::fmt::Write as _;
use std::io::{self, IsTerminal, Write as _};
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Result, bail};
use clap::{Args, Parser, Subcommand};

use xpx::CheckOptions;
pub use xpx::config::FailOn;
use xpx::config::{Config, TypeCheckMode, parse_python_version};
use xpx::diagnostic::{OutputFormat, format_diagnostics};
use xpx::python_ast::PythonVersion;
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

#[derive(Debug, Args)]
pub struct ConfigArgs {
    /// Path to an `xpx.toml` or `pyproject.toml` configuration file
    #[arg(long, value_name = "PATH", conflicts_with = "no_config")]
    pub config: Option<PathBuf>,

    /// Ignore configuration files and use CLI flags and defaults only
    #[arg(long)]
    pub no_config: bool,
}

#[derive(Debug, Args)]
pub struct CheckArgs {
    /// Files or directories to check
    #[arg(default_value = ".")]
    pub paths: Vec<PathBuf>,

    /// Apply autofixes in place (safe only unless `--unsafe-fixes` or config `unsafe-fixes = true` is set)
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

    /// Output format (defaults to configured `format` or `pretty`)
    #[arg(long, value_enum)]
    pub format: Option<OutputFormat>,

    /// Minimum diagnostic severity to report and autofix (defaults to configured `min-severity` or `hint`)
    #[arg(long, value_enum)]
    pub min_severity: Option<Severity>,

    /// Minimum remaining diagnostic severity that causes exit code 1 (defaults to configured `fail-on` or `--min-severity`)
    #[arg(long, value_enum)]
    pub fail_on: Option<FailOn>,

    /// Exit with code 0 even when diagnostics remain (equivalent to `--fail-on never`)
    #[arg(long, conflicts_with = "fail_on")]
    pub exit_zero: bool,

    /// Path to a Python interpreter or environment (reserved for type-aware rules; defaults to configured `python`)
    #[arg(long, value_name = "PATH")]
    pub python: Option<PathBuf>,

    /// Target Python version as `major.minor` (e.g. `3.12`; reserved for type-aware rules, defaults to configured `python-version`)
    #[arg(long, value_name = "VER", value_parser = parse_python_version)]
    pub python_version: Option<PythonVersion>,

    /// Control type-aware rule execution (`auto` or `off`)
    #[arg(long, value_enum, default_value_t = TypeCheckMode::Auto)]
    pub type_check: TypeCheckMode,

    #[command(flatten)]
    pub config: ConfigArgs,
}

#[derive(Debug)]
struct ResolvedCheck {
    options: CheckOptions,
    format: OutputFormat,
    fail_on: Option<Severity>,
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

pub fn resolve_fail_on(
    min_severity: Severity,
    cli_fail_on: Option<FailOn>,
    config_fail_on: Option<FailOn>,
    exit_zero: bool,
) -> Result<Option<Severity>> {
    if exit_zero {
        return Ok(None);
    }
    if let Some(fail_on) = cli_fail_on {
        let threshold = fail_on.threshold();
        if let Some(threshold) = threshold
            && !threshold.meets(min_severity)
        {
            bail!(
                "`fail-on` (`{}`) cannot be less severe than `min-severity` (`{}`)",
                fail_on.as_str(),
                min_severity.as_str(),
            );
        }
        return Ok(threshold);
    }
    match config_fail_on {
        None => Ok(Some(min_severity)),
        Some(FailOn::Never) => Ok(None),
        Some(fail_on) => {
            let Some(threshold) = fail_on.threshold() else {
                return Ok(None);
            };
            // Clamp an inherited configured `fail-on` threshold up to `min_severity` when CLI
            // `--min-severity` is stricter, because diagnostics below `min_severity` are omitted.
            Ok(Some(if threshold.meets(min_severity) {
                threshold
            } else {
                min_severity
            }))
        }
    }
}

fn load_config(args: &CheckArgs) -> Result<Config> {
    if args.config.no_config {
        Ok(Config::default())
    } else if let Some(path) = &args.config.config {
        Config::load_file(path)
    } else {
        Config::discover(&args.paths)
    }
}

fn resolve_check(args: &CheckArgs, config: Config) -> Result<ResolvedCheck> {
    if args.unsafe_fixes && !args.fix {
        bail!("`--unsafe-fixes` requires `--fix`");
    }

    let format = args
        .format
        .or_else(|| config.format())
        .unwrap_or(OutputFormat::Pretty);
    let min_severity = args
        .min_severity
        .or_else(|| config.min_severity())
        .unwrap_or(Severity::Hint);
    let fail_on = resolve_fail_on(min_severity, args.fail_on, config.fail_on(), args.exit_zero)?;

    if let Some(ref python_path) = args.python
        && python_path
            .to_str()
            .is_some_and(|raw| raw.trim().is_empty())
    {
        bail!("`--python` cannot be empty");
    }

    let select = if args.select.is_empty() {
        config.select()
    } else {
        Some(&args.select[..])
    };
    let ignore = if args.ignore.is_empty() {
        config.ignore().unwrap_or(&[])
    } else {
        &args.ignore[..]
    };
    let rule_set = RuleSet::from_optional_selectors_with_mode(select, ignore, args.type_check)?;
    let unsafe_fixes = args.fix && (args.unsafe_fixes || config.unsafe_fixes().unwrap_or(false));
    let python = args
        .python
        .clone()
        .or_else(|| config.python().map(std::path::Path::to_path_buf));
    let python_version = args.python_version.or_else(|| config.python_version());

    Ok(ResolvedCheck {
        options: CheckOptions {
            rule_set,
            min_severity,
            fix: args.fix,
            unsafe_fixes,
            capture_sources: format == OutputFormat::Pretty,
            python,
            python_version,
            type_check: args.type_check,
            config,
        },
        format,
        fail_on,
    })
}

pub fn run(cli: &Cli) -> Result<ExitCode> {
    match &cli.command {
        Command::Check(args) => run_check(args),
        Command::Rules => run_rules(),
    }
}

pub fn run_check(args: &CheckArgs) -> Result<ExitCode> {
    let config = load_config(args)?;
    let resolved = resolve_check(args, config)?;
    let summary = xpx::check_paths(&args.paths, &resolved.options)?;

    if resolved.format != OutputFormat::Json {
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

    let rendered = format_diagnostics(&summary, resolved.format, should_style_stdout());
    if !rendered.is_empty() {
        write_stdout(&rendered)?;
    }

    if resolved.format != OutputFormat::Json {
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

    let has_failing_diagnostic = resolved.fail_on.is_some_and(|threshold| {
        summary
            .diagnostics
            .iter()
            .any(|diag| diag.severity.meets(threshold))
    });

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
    fn resolve_fail_on_defaults_and_overrides() {
        let default_args = parse_check(&[]).expect("default check parses");
        let default_resolved = resolve_check(&default_args, Config::default()).expect("ok");
        assert_eq!(default_resolved.options.min_severity, Severity::Hint);
        assert_eq!(default_resolved.fail_on, Some(Severity::Hint));

        let min_warn = parse_check(&["--min-severity", "warning"]).expect("parses");
        let warn_resolved = resolve_check(&min_warn, Config::default()).expect("ok");
        assert_eq!(warn_resolved.fail_on, Some(Severity::Warning));

        let advisory =
            parse_check(&["--min-severity", "info", "--fail-on", "warning"]).expect("parses");
        let adv_resolved = resolve_check(&advisory, Config::default()).expect("ok");
        assert_eq!(adv_resolved.fail_on, Some(Severity::Warning));

        let exit_zero = parse_check(&["--min-severity", "error", "--exit-zero"]).expect("parses");
        let ez_resolved = resolve_check(&exit_zero, Config::default()).expect("ok");
        assert_eq!(ez_resolved.fail_on, None);

        let fail_never =
            parse_check(&["--min-severity", "error", "--fail-on", "never"]).expect("parses");
        let never_resolved = resolve_check(&fail_never, Config::default()).expect("ok");
        assert_eq!(never_resolved.fail_on, None);
    }

    #[test]
    fn cli_flags_override_config_values_and_preserve_unsafe_fixes_semantics() {
        let cfg = Config::parse_xpx_toml(
            r#"
select = ["pandas"]
ignore = ["pandas/plot-kind-argument"]
format = "json"
min-severity = "info"
fail-on = "warning"
unsafe-fixes = true
"#,
            std::path::Path::new("/proj"),
            None,
        )
        .expect("valid config");

        // Without CLI overrides, config values apply; `unsafe-fixes = true` does not fail without `--fix`.
        let bare = parse_check(&[]).expect("parses");
        let res =
            resolve_check(&bare, cfg.clone()).expect("config unsafe-fixes allowed without --fix");
        assert_eq!(res.format, OutputFormat::Json);
        assert_eq!(res.options.min_severity, Severity::Info);
        assert_eq!(res.fail_on, Some(Severity::Warning));
        assert!(!res.options.fix);
        assert!(!res.options.unsafe_fixes);

        // With `--fix`, config `unsafe-fixes = true` activates unsafe fixes.
        let with_fix = parse_check(&["--fix"]).expect("parses");
        let res_fix = resolve_check(&with_fix, cfg.clone()).expect("ok");
        assert!(res_fix.options.fix);
        assert!(res_fix.options.unsafe_fixes);

        // Explicit CLI flags override config values.
        let cli_override = parse_check(&[
            "--format",
            "concise",
            "--min-severity",
            "warning",
            "--fail-on",
            "error",
            "--select",
            "arch",
        ])
        .expect("parses");
        let res_override = resolve_check(&cli_override, cfg.clone()).expect("ok");
        assert_eq!(res_override.format, OutputFormat::Concise);
        assert_eq!(res_override.options.min_severity, Severity::Warning);
        assert_eq!(res_override.fail_on, Some(Severity::Error));
        assert!(
            res_override
                .options
                .rule_set
                .is_enabled(&xpx::rules::arch::reindex_is_default::RULE)
        );
        assert!(
            !res_override
                .options
                .rule_set
                .is_enabled(&xpx::rules::pandas::apply_pd_series::RULE)
        );

        // `--exit-zero` overrides configured `fail-on`.
        let ez = parse_check(&["--exit-zero"]).expect("parses");
        let res_ez = resolve_check(&ez, cfg.clone()).expect("ok");
        assert_eq!(res_ez.fail_on, None);

        // CLI `--min-severity error` clamps a less severe inherited config `fail-on = "warning"`.
        let stricter_min = parse_check(&["--min-severity", "error"]).expect("parses");
        let res_clamped = resolve_check(&stricter_min, cfg).expect("clamps config fail-on");
        assert_eq!(res_clamped.options.min_severity, Severity::Error);
        assert_eq!(res_clamped.fail_on, Some(Severity::Error));

        // Explicit CLI `--fail-on` below configured `min-severity` still errors.
        let cfg_err_min = Config::parse_xpx_toml(
            "min-severity = \"error\"\n",
            std::path::Path::new("/proj"),
            None,
        )
        .expect("valid config");
        let bad_cli_fail = parse_check(&["--fail-on", "warning"]).expect("parses");
        assert!(resolve_check(&bad_cli_fail, cfg_err_min).is_err());

        // `select = []` in config selects zero rules (not all rules).
        let empty_select_cfg =
            Config::parse_xpx_toml("select = []\n", std::path::Path::new("/proj"), None)
                .expect("valid config");
        let res_empty = resolve_check(&bare, empty_select_cfg).expect("ok");
        assert!(res_empty.options.rule_set.enabled_packs().is_empty());
        assert!(
            !res_empty
                .options
                .rule_set
                .is_enabled(&xpx::rules::python::import_alias::RULE)
        );

        // `--config` and `--no-config` conflict.
        assert!(parse_check(&["--config", "xpx.toml", "--no-config"]).is_err());
    }

    #[test]
    fn python_and_type_check_cli_flags_override_config_and_validate() {
        let cfg = Config::parse_xpx_toml(
            r#"
python = "/env/bin/python"
python-version = "3.11"
"#,
            std::path::Path::new("/proj"),
            None,
        )
        .expect("valid config");

        let bare = parse_check(&[]).expect("parses");
        let inherited = resolve_check(&bare, cfg.clone()).expect("ok");
        assert_eq!(
            inherited.options.python.as_deref(),
            Some(std::path::Path::new("/env/bin/python"))
        );
        assert_eq!(inherited.options.python_version, Some(PythonVersion::PY311));
        assert_eq!(inherited.options.type_check, TypeCheckMode::Auto);

        let cli_args = parse_check(&[
            "--python",
            "/override/bin/python",
            "--python-version",
            "3.12",
            "--type-check",
            "off",
        ])
        .expect("parses");
        let overridden = resolve_check(&cli_args, cfg).expect("ok");
        assert_eq!(
            overridden.options.python.as_deref(),
            Some(std::path::Path::new("/override/bin/python"))
        );
        assert_eq!(
            overridden.options.python_version,
            Some(PythonVersion::PY312)
        );
        assert_eq!(overridden.options.type_check, TypeCheckMode::Off);

        // Invalid `--python-version` and empty/whitespace `--python` fail cleanly.
        assert!(parse_check(&["--python-version", "3.12.1"]).is_err());
        assert!(parse_check(&["--python-version", "not-a-version"]).is_err());
        assert!(parse_check(&["--python", ""]).is_err());
        let blank_python = parse_check(&["--python", "   "]).expect("clap parses whitespace path");
        assert!(resolve_check(&blank_python, Config::default()).is_err());
    }
}
