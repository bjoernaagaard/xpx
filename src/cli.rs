use std::fmt::Write as _;
use std::io::{self, IsTerminal, Write as _};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Result, anyhow, bail};
use clap::{Args, Parser, Subcommand};
use serde::Serialize;

use crate::rule_docs::{self, RuleExample};

use xpx::baseline::BaselineArgs;
pub use xpx::config::FailOn;
use xpx::config::{Config, parse_python_version};
use xpx::diagnostic::{
    FormatOptions, OutputFormat, format_diagnostics_with_options, format_diffs, format_fix_summary,
    format_statistics,
};
use xpx::notebook::report_location;
use xpx::python_ast::PythonVersion;
use xpx::registry::{FixSafety, META_RULES, Pack, RuleMeta, RuleTier, Severity, all_rules};
use xpx::{CheckOptions, CheckSummary, FileIoError, FixOutput};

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
    /// Run the language server over standard input and output
    Server,
    /// Parse and check Python files
    Check(Box<CheckArgs>),
    /// List registered rules
    Rules(RulesArgs),
    /// Show detailed metadata for a single rule
    Rule(RuleArgs),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum RulesFormat {
    #[default]
    Text,
    Json,
}

#[derive(Debug, Args)]
pub struct RulesArgs {
    /// Output format (`text` or `json`)
    #[arg(long, value_enum, default_value_t = RulesFormat::Text)]
    pub format: RulesFormat,

    /// Filter rules to a specific pack (e.g. `arch`, `pandas`, `python`)
    #[arg(long, value_name = "PACK")]
    pub pack: Option<String>,

    /// Filter rules by default severity (`error`, `warning`, `info`, `hint`)
    #[arg(long, value_enum)]
    pub severity: Option<Severity>,

    /// Show only rules that provide an autofix (`safe`, `unsafe`, or `mixed`)
    #[arg(long)]
    pub fixable: bool,
}

#[derive(Debug, Args)]
pub struct RuleArgs {
    /// Full rule ID (e.g. `arch/reindex-is-default`)
    pub id: String,

    /// Output format (`text` or `json`)
    #[arg(long, value_enum, default_value_t = RulesFormat::Text)]
    pub format: RulesFormat,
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
pub struct FixArgs {
    /// Apply autofixes in place, or write fixed source to stdout when reading from stdin (safe only unless `--unsafe-fixes` or config `unsafe-fixes = true` is set)
    #[arg(long, conflicts_with = "diff")]
    pub fix: bool,

    /// Preview autofixes as a unified diff on stdout (overrides `--format`) without modifying files on disk
    #[arg(long)]
    pub diff: bool,

    /// Include unsafe autofixes when `--fix` or `--diff` is set
    #[arg(long)]
    pub unsafe_fixes: bool,
}

#[derive(Debug, Args)]
pub struct CheckArgs {
    /// Files or directories to check (defaults to `.`; pass `-` to read from stdin)
    pub paths: Vec<PathBuf>,

    /// Report upgrade impact at a hypothetical library version (repeatable, read-only)
    #[arg(long, value_name = "pkg=version", conflicts_with_all = ["fix", "diff", "unsafe_fixes", "statistics", "show_fixes"])]
    pub target: Vec<String>,

    /// Virtual filename to associate with source read from stdin (`-`)
    #[arg(long, value_name = "PATH")]
    pub stdin_filename: Option<PathBuf>,

    /// Show deterministic per-rule diagnostic counts instead of individual diagnostics
    #[arg(long, conflicts_with = "diff")]
    pub statistics: bool,

    /// Show a per-rule summary of applied/previewed fixes (and suggested fix patches in pretty output)
    #[arg(long)]
    pub show_fixes: bool,

    #[command(flatten)]
    pub fix: FixArgs,

    #[command(flatten)]
    pub regression: BaselineArgs,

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

    /// Fail on a minimum severity or never
    #[arg(long, value_enum)]
    pub fail_on: Option<FailOn>,

    /// Exit with code 0 even when diagnostics remain (equivalent to `--fail-on never`)
    #[arg(long, conflicts_with = "fail_on")]
    pub exit_zero: bool,

    /// Target Python version as `major.minor` (e.g. `3.12`; used for PEP 508 dependency marker evaluation; defaults to configured `python-version`)
    #[arg(long, value_name = "VER", value_parser = parse_python_version)]
    pub python_version: Option<PythonVersion>,

    /// Maximum number of worker threads (defaults to `RAYON_NUM_THREADS` or available CPU count)
    #[arg(short = 'j', long, value_name = "N", value_parser = parse_jobs)]
    pub jobs: Option<NonZeroUsize>,

    #[command(flatten)]
    pub config: ConfigArgs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InputMode<'a> {
    DefaultCwd,
    Paths(&'a [PathBuf]),
    Stdin(&'a Path),
}

#[derive(Debug)]
struct ResolvedCheck {
    options: CheckOptions,
    format: OutputFormat,
    fail_on: Option<Severity>,
}

#[derive(Debug, Serialize)]
struct RuleInfo {
    id: &'static str,
    pack: Pack,
    name: &'static str,
    severity: Severity,
    fix_safety: FixSafety,
    fixable: bool,
    opt_in: bool,
    tier: RuleTier,
    requires_types: bool,
    summary: &'static str,
}

impl RuleInfo {
    fn from_meta(rule: &'static RuleMeta) -> Self {
        Self {
            id: rule.id,
            pack: rule.pack,
            opt_in: rule.pack.meta().opt_in,
            name: rule.name,
            severity: rule.severity,
            fix_safety: rule.fix_safety,
            fixable: !matches!(rule.fix_safety, FixSafety::None),
            tier: RuleTier::Pure,
            requires_types: false,
            summary: rule.summary,
        }
    }
}

#[derive(Debug, Serialize)]
struct RuleDetail {
    #[serde(flatten)]
    info: RuleInfo,
    fix_advice: &'static str,
    explanation: &'static str,
    examples: &'static [RuleExample],
}

const fn fix_safety_str(safety: FixSafety) -> &'static str {
    match safety {
        FixSafety::Safe => "safe",
        FixSafety::Unsafe => "unsafe",
        FixSafety::Mixed => "mixed",
        FixSafety::None => "none",
    }
}

const fn rule_tier_str(tier: RuleTier) -> &'static str {
    match tier {
        RuleTier::Pure => "pure",
    }
}

fn discoverable_rules() -> Vec<&'static RuleMeta> {
    let mut rules: Vec<&'static RuleMeta> = all_rules()
        .iter()
        .chain(META_RULES.iter())
        .copied()
        .collect();
    rules.sort_by_key(|rule| rule.id);
    rules
}

fn write_stdout(text: &str) -> io::Result<()> {
    let mut out = io::stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Err(err) => Err(err),
    }
}

fn write_stderr(text: &str) {
    let mut err = io::stderr().lock();
    let _ = err.write_all(text.as_bytes()).and_then(|()| err.flush());
}

fn should_style_stdout() -> bool {
    io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none()
}

fn should_style_stderr() -> bool {
    io::stderr().is_terminal() && std::env::var_os("NO_COLOR").is_none()
}

fn resolve_threshold(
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

fn resolve_input_mode(args: &CheckArgs) -> Result<InputMode<'_>> {
    if let Some(ref filename) = args.stdin_filename
        && (filename.as_os_str().is_empty()
            || filename.to_str().is_some_and(|raw| raw.trim().is_empty()))
    {
        bail!("`--stdin-filename` cannot be empty");
    }

    let has_stdin_marker = args.paths.iter().any(|path| path.as_os_str() == "-");
    if has_stdin_marker {
        if args.paths.len() > 1 {
            bail!("cannot combine stdin (`-`) with other input paths");
        }
        let virtual_path = args.stdin_filename.as_deref().unwrap_or(Path::new("-"));
        return Ok(InputMode::Stdin(virtual_path));
    }

    if args.paths.is_empty() {
        if let Some(filename) = args.stdin_filename.as_deref() {
            return Ok(InputMode::Stdin(filename));
        }
        return Ok(InputMode::DefaultCwd);
    }

    if args.stdin_filename.is_some() {
        bail!(
            "`--stdin-filename` can only be used when reading from stdin (`-` or no input paths)"
        );
    }

    Ok(InputMode::Paths(&args.paths))
}

fn load_config(args: &CheckArgs, input: InputMode<'_>) -> Result<Config> {
    if args.config.no_config {
        Ok(Config::default())
    } else if let Some(path) = &args.config.config {
        Config::load_file_for(path, &args.select, &args.ignore)
    } else {
        let discover = |paths: &[PathBuf]| Config::discover_for(paths, &args.select, &args.ignore);
        match input {
            InputMode::DefaultCwd => discover(&[PathBuf::from(".")]),
            InputMode::Paths(paths) => discover(paths),
            InputMode::Stdin(virtual_path) => discover(&[virtual_path.to_path_buf()]),
        }
    }
}

fn resolve_check(args: &CheckArgs, input: InputMode<'_>, config: Config) -> Result<ResolvedCheck> {
    let fix_active = args.fix.fix || args.fix.diff;
    if args.fix.unsafe_fixes && !fix_active {
        bail!("`--unsafe-fixes` requires `--fix` or `--diff`");
    }

    let stdin_fix = matches!(input, InputMode::Stdin(_)) && args.fix.fix;
    if stdin_fix && args.statistics {
        bail!("`--statistics` is not supported with `--fix` when reading from stdin");
    }
    if stdin_fix
        && let Some(cli_format) = args.format
        && cli_format.is_structured()
    {
        bail!(
            "`--format {}` is not supported with `--fix` when reading from stdin (fixed source is written to stdout)",
            cli_format.as_str()
        );
    }

    let raw_format = args
        .format
        .or_else(|| config.format())
        .unwrap_or(OutputFormat::Pretty);
    if args.statistics && matches!(raw_format, OutputFormat::Github | OutputFormat::Sarif) {
        bail!(
            "`--statistics` is not supported with `{}` output format (pass `--format pretty`, `--format concise`, or `--format json`)",
            raw_format.as_str()
        );
    }
    let format = if stdin_fix && raw_format.is_structured() {
        OutputFormat::Concise
    } else {
        raw_format
    };
    let min_severity = args
        .min_severity
        .or_else(|| config.min_severity())
        .unwrap_or(Severity::Hint);

    let (select, ignore) = config.selectors(&args.select, &args.ignore);
    let rule_set = config.rule_set(select, ignore)?;
    let fail_on = resolve_threshold(min_severity, args.fail_on, config.fail_on(), args.exit_zero)?;
    let unsafe_fixes =
        fix_active && (args.fix.unsafe_fixes || config.unsafe_fixes().unwrap_or(false));
    let python_version = args.python_version.or_else(|| config.python_version());
    let mut config = match args.python_version {
        Some(version) => config.with_python_version(version),
        None => config,
    };
    if !args.target.is_empty() {
        if args.regression.active() {
            bail!("--target is incompatible with --baseline and --write-baseline");
        }
        if matches!(format, OutputFormat::Github | OutputFormat::Sarif) {
            bail!("--target requires pretty, concise or json output");
        }
        config.targets = xpx::upgrade::Targets::parse(&args.target)?;
    }
    let capture_sources = if !args.target.is_empty() {
        format == OutputFormat::Json
    } else if stdin_fix {
        format.needs_sources()
    } else {
        !args.fix.diff && !args.statistics && format.needs_sources()
    };

    Ok(ResolvedCheck {
        options: CheckOptions {
            rule_set,
            min_severity,
            fix: args.fix.fix,
            fix_output: if args.fix.diff {
                FixOutput::Diff
            } else {
                FixOutput::InPlace
            },
            unsafe_fixes,
            capture_sources,
            python_version,
            config,
        },
        format,
        fail_on,
    })
}

fn check_stdin_reader(
    mut reader: impl io::Read,
    virtual_path: &Path,
    options: &CheckOptions,
) -> (CheckSummary, Option<String>) {
    let mut summary = CheckSummary {
        files_checked: 1,
        ..CheckSummary::default()
    };
    let mut source = String::new();
    if let Err(err) = reader.read_to_string(&mut source) {
        summary.io_errors.push(FileIoError {
            path: virtual_path.to_path_buf(),
            message: err.to_string(),
        });
        return (summary, None);
    }

    let result = xpx::check_source_with_options(&source, virtual_path, options);
    summary.fixes_applied = result.fixes_applied;
    summary.fix_counts = result.fix_counts;
    summary.max_fixed_severity = result.max_fixed_severity;
    if let Some(err) = result.io_error {
        summary.io_errors.push(err);
        return (summary, None);
    }
    if let Some(err) = result.syntax_error {
        summary.syntax_errors.push(err);
    }
    summary.fix_warnings.extend(result.fix_warnings);
    summary.diagnostics = result.diagnostics;
    summary
        .diagnostics
        .sort_by(|a, b| a.location.cmp(&b.location).then(a.rule.id.cmp(b.rule.id)));
    if let Some(map) = result.notebook {
        summary.notebooks.insert(virtual_path.to_path_buf(), map);
    }
    if let Some(captured) = result.source {
        summary.sources.insert(virtual_path.to_path_buf(), captured);
    }

    let fixed_source = if options.fix {
        Some(match result.diff {
            Some(diff) => diff.fixed,
            None => source,
        })
    } else {
        if let Some(diff) = result.diff {
            summary.diffs.push(diff);
        }
        None
    };

    (summary, fixed_source)
}

fn emit_stderr_errors(summary: &CheckSummary) {
    let mut buf = String::new();
    for warning in &summary.fix_warnings {
        let _ = writeln!(buf, "warning: {}", warning.display(&summary.notebooks));
    }
    for err in &summary.io_errors {
        let _ = writeln!(buf, "{}: io error: {}", err.path.display(), err.message);
    }
    for err in &summary.syntax_errors {
        let _ = writeln!(
            buf,
            "{}:{}: syntax error: {}",
            err.path.display(),
            report_location(&summary.notebooks, &err.path, err.location),
            err.message
        );
    }
    if !buf.is_empty() {
        write_stderr(&buf);
    }
}

fn emit_stderr_footer(summary: &CheckSummary, args: &CheckArgs) {
    let mut buf = String::new();
    if summary.fixes_applied > 0 {
        if args.show_fixes {
            buf.push_str(&format_fix_summary(summary, args.fix.diff));
        } else if args.fix.diff {
            let _ = writeln!(buf, "Would fix {} issue(s).", summary.fixes_applied);
        } else {
            let _ = writeln!(buf, "Fixed {} issue(s).", summary.fixes_applied);
        }
    }
    let findings = summary.syntax_errors.len() + summary.diagnostics.len();
    if findings == 0 && summary.io_errors.is_empty() {
        let _ = writeln!(buf, "Checked {} Python files.", summary.files_checked);
    } else {
        let _ = writeln!(
            buf,
            "Checked {} Python files; found {} issue(s) and {} IO error(s).",
            summary.files_checked,
            findings,
            summary.io_errors.len()
        );
    }
    if let Some(report) = &summary.comparison {
        let _ = writeln!(buf, "{report}");
        if let Some(warning) = &report.warning {
            let _ = writeln!(buf, "warning: {warning}");
        }
    }
    write_stderr(&buf);
}

pub fn run(cli: &Cli) -> Result<ExitCode> {
    match &cli.command {
        Command::Server => crate::server::run(),
        Command::Check(args) => run_check(args),
        Command::Rules(args) => run_rules(args),
        Command::Rule(args) => run_rule(args),
    }
}

const DEFAULT_MAX_JOBS: usize = 1024;

fn max_supported_jobs() -> usize {
    let cpus = std::thread::available_parallelism().map_or(1, NonZeroUsize::get);
    cpus.max(DEFAULT_MAX_JOBS).min(rayon::max_num_threads())
}

fn parse_jobs(raw: &str) -> Result<NonZeroUsize, String> {
    let parsed: NonZeroUsize = raw
        .parse()
        .map_err(|_| format!("invalid value '{raw}' for '--jobs': expected a positive integer"))?;
    let max = max_supported_jobs();
    if parsed.get() > max {
        return Err(format!(
            "`{raw}` exceeds the maximum supported worker count ({max})"
        ));
    }
    Ok(parsed)
}

fn explicit_file_job_cap(input: InputMode<'_>, regression_active: bool) -> Option<usize> {
    match input {
        InputMode::Paths(paths)
            if !regression_active && !paths.is_empty() && paths.iter().all(|p| p.is_file()) =>
        {
            Some(paths.len())
        }
        InputMode::DefaultCwd | InputMode::Paths(_) | InputMode::Stdin(_) => None,
    }
}

fn effective_pure_jobs(
    jobs: Option<NonZeroUsize>,
    input: InputMode<'_>,
    regression_active: bool,
) -> Option<NonZeroUsize> {
    let requested = jobs?;
    match explicit_file_job_cap(input, regression_active) {
        Some(limit) => NonZeroUsize::new(requested.get().min(limit)),
        None => Some(requested),
    }
}

fn configure_rayon_jobs(jobs: Option<NonZeroUsize>) -> Result<()> {
    if let Some(num_threads) = jobs {
        rayon::ThreadPoolBuilder::new()
            .num_threads(num_threads.get())
            .build_global()
            .map_err(|err| anyhow!("failed to configure `--jobs {num_threads}`: {err}"))?;
    }
    Ok(())
}

pub fn run_check(args: &CheckArgs) -> Result<ExitCode> {
    let input = resolve_input_mode(args)?;
    if matches!(input, InputMode::Stdin(_)) && args.regression.active() {
        bail!("--baseline and --write-baseline require files on disk, not stdin");
    }
    let config = load_config(args, input)?;
    let resolved = resolve_check(args, input, config)?;
    if !matches!(input, InputMode::Stdin(_)) {
        configure_rayon_jobs(effective_pure_jobs(
            args.jobs,
            input,
            args.regression.active(),
        ))?;
    }
    let stdin_fix = matches!(input, InputMode::Stdin(_)) && args.fix.fix;
    let check = |paths: &[PathBuf]| {
        if args.regression.active() {
            args.regression.check(paths, &resolved.options)
        } else {
            xpx::check_paths(paths, &resolved.options)
        }
    };
    let (mut summary, stdin_fixed_source) = match input {
        InputMode::DefaultCwd => (check(&[PathBuf::from(".")])?, None),
        InputMode::Paths(paths) => (check(paths)?, None),
        InputMode::Stdin(virtual_path) => {
            check_stdin_reader(io::stdin().lock(), virtual_path, &resolved.options)
        }
    };

    if stdin_fix {
        // Write fixed/preserved source to stdout before any stderr diagnostics or status lines
        // so stdout write failures surface immediately and stderr failures never lose user code.
        if let Some(fixed_source) = stdin_fixed_source
            && !fixed_source.is_empty()
        {
            write_stdout(&fixed_source)?;
        }
        emit_stderr_errors(&summary);
        if !summary.diagnostics.is_empty() {
            let rendered_diags = format_diagnostics_with_options(
                &summary,
                resolved.format,
                FormatOptions {
                    styled: should_style_stderr(),
                    show_fixes: args.show_fixes,
                },
            );
            if !rendered_diags.is_empty() {
                write_stderr(&rendered_diags);
            }
        }
        emit_stderr_footer(&summary, args);
    } else {
        let emit_stderr = args.fix.diff || !resolved.format.is_structured() || args.statistics;
        if emit_stderr {
            emit_stderr_errors(&summary);
        }

        let rendered = if !args.target.is_empty() {
            resolved
                .options
                .config
                .targets
                .render(&mut summary, resolved.format)?
        } else if args.fix.diff {
            format_diffs(&summary.diffs)
        } else if args.statistics {
            format_statistics(&summary, resolved.format)
        } else {
            format_diagnostics_with_options(
                &summary,
                resolved.format,
                FormatOptions {
                    styled: should_style_stdout(),
                    show_fixes: args.show_fixes,
                },
            )
        };
        if !rendered.is_empty() {
            write_stdout(&rendered)?;
        }

        if args.fix.diff || !resolved.format.is_structured() {
            emit_stderr_footer(&summary, args);
        } else if args.show_fixes && summary.fixes_applied > 0 {
            write_stderr(&format_fix_summary(&summary, false));
        }
    }

    let has_failing_diagnostic = args.regression.write_baseline.is_none()
        && summary.diagnostics.iter().any(|diag| {
            resolved
                .fail_on
                .is_some_and(|threshold| diag.severity.meets(threshold))
        });
    let has_failing_preview = args.fix.diff
        && !summary.diffs.is_empty()
        && resolved.fail_on.is_some_and(|threshold| {
            summary
                .max_fixed_severity
                .is_some_and(|sev| sev.meets(threshold))
        });

    if !summary.io_errors.is_empty() {
        Ok(ExitCode::from(EXIT_ERROR))
    } else if !summary.syntax_errors.is_empty() || has_failing_diagnostic || has_failing_preview {
        Ok(ExitCode::from(EXIT_FINDINGS))
    } else {
        Ok(ExitCode::from(EXIT_OK))
    }
}

fn run_rules(args: &RulesArgs) -> Result<ExitCode> {
    let pack_filter = match args.pack.as_deref() {
        Some(pack_name) => {
            let Some(&pack) = Pack::ALL.iter().find(|p| p.as_str() == pack_name) else {
                bail!("unknown pack `{pack_name}`");
            };
            Some(pack)
        }
        None => None,
    };

    let filtered: Vec<&'static RuleMeta> = discoverable_rules()
        .into_iter()
        .filter(|rule| pack_filter.is_none_or(|pack| rule.pack == pack))
        .filter(|rule| args.severity.is_none_or(|sev| rule.severity == sev))
        .filter(|rule| !args.fixable || !matches!(rule.fix_safety, FixSafety::None))
        .collect();

    let out = match args.format {
        RulesFormat::Text => {
            let mut buf = String::new();
            for rule in filtered {
                let _ = writeln!(
                    buf,
                    "{:<40} {:<7} {:<6} {}{}",
                    rule.id,
                    rule.severity.as_str(),
                    fix_safety_str(rule.fix_safety),
                    if rule.pack.meta().opt_in {
                        "[opt-in] "
                    } else {
                        ""
                    },
                    rule.summary
                );
            }
            buf
        }
        RulesFormat::Json => {
            let items: Vec<RuleInfo> = filtered.into_iter().map(RuleInfo::from_meta).collect();
            let mut json = serde_json::to_string_pretty(&items)?;
            json.push('\n');
            json
        }
    };

    if !out.is_empty() {
        write_stdout(&out)?;
    }
    Ok(ExitCode::from(EXIT_OK))
}

fn run_rule(args: &RuleArgs) -> Result<ExitCode> {
    let rules = discoverable_rules();
    let Some(&rule) = rules.iter().find(|rule| rule.id == args.id) else {
        let suggestions: Vec<&'static str> = rules
            .iter()
            .filter(|rule| rule.name == args.id)
            .map(|rule| rule.id)
            .collect();
        if suggestions.is_empty() {
            bail!("unknown rule `{}`", args.id);
        }
        bail!(
            "unknown rule `{}` (did you mean {}?)",
            args.id,
            suggestions.join(", ")
        );
    };

    let info = RuleInfo::from_meta(rule);
    let doc = rule_docs::lookup(rule.id);
    let out = match args.format {
        RulesFormat::Text => {
            let mut buf = String::new();
            let _ = writeln!(buf, "id:             {}", info.id);
            let _ = writeln!(buf, "pack:           {}", info.pack.as_str());
            let _ = writeln!(buf, "opt-in:         {}", info.opt_in);
            let _ = writeln!(buf, "name:           {}", info.name);
            let _ = writeln!(buf, "severity:       {}", info.severity.as_str());
            let _ = writeln!(buf, "fix-safety:     {}", fix_safety_str(info.fix_safety));
            let _ = writeln!(buf, "tier:           {}", rule_tier_str(info.tier));
            let _ = writeln!(buf, "requires-types: {}", info.requires_types);
            let _ = writeln!(buf, "summary:        {}", info.summary);
            rule_docs::append_terminal_sections(&mut buf, info.fix_safety, doc);
            buf
        }
        RulesFormat::Json => {
            let detail = RuleDetail {
                fix_advice: rule_docs::fix_advice(info.fix_safety),
                explanation: doc.map_or("", |entry| entry.explanation.as_str()),
                examples: doc.map_or(&[], |entry| entry.examples.as_slice()),
                info,
            };
            let mut json = serde_json::to_string_pretty(&detail)?;
            json.push('\n');
            json
        }
    };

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
            Command::Check(check) => Ok(*check),
            Command::Server | Command::Rules(_) | Command::Rule(_) => {
                unreachable!("parsed check subcommand")
            }
        }
    }

    fn resolve_for_test(args: &CheckArgs, config: Config) -> Result<ResolvedCheck> {
        let input = resolve_input_mode(args)?;
        resolve_check(args, input, config)
    }

    #[test]
    fn resolve_fail_on_defaults_and_overrides() {
        let default_args = parse_check(&[]).expect("default check parses");
        let default_resolved = resolve_for_test(&default_args, Config::default()).expect("ok");
        assert_eq!(default_resolved.options.min_severity, Severity::Hint);
        assert_eq!(default_resolved.fail_on, Some(Severity::Hint));

        let min_warn = parse_check(&["--min-severity", "warning"]).expect("parses");
        let warn_resolved = resolve_for_test(&min_warn, Config::default()).expect("ok");
        assert_eq!(warn_resolved.fail_on, Some(Severity::Warning));

        let advisory =
            parse_check(&["--min-severity", "info", "--fail-on", "warning"]).expect("parses");
        let adv_resolved = resolve_for_test(&advisory, Config::default()).expect("ok");
        assert_eq!(adv_resolved.fail_on, Some(Severity::Warning));

        let exit_zero = parse_check(&["--min-severity", "error", "--exit-zero"]).expect("parses");
        let ez_resolved = resolve_for_test(&exit_zero, Config::default()).expect("ok");
        assert_eq!(ez_resolved.fail_on, None);

        let fail_never =
            parse_check(&["--min-severity", "error", "--fail-on", "never"]).expect("parses");
        let never_resolved = resolve_for_test(&fail_never, Config::default()).expect("ok");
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
            Path::new("/proj"),
            None,
        )
        .expect("valid config");

        // Without CLI overrides, config values apply; `unsafe-fixes = true` does not fail without `--fix`.
        let bare = parse_check(&[]).expect("parses");
        let res = resolve_for_test(&bare, cfg.clone())
            .expect("config unsafe-fixes allowed without --fix");
        assert_eq!(res.format, OutputFormat::Json);
        assert_eq!(res.options.min_severity, Severity::Info);
        assert_eq!(res.fail_on, Some(Severity::Warning));
        assert!(!res.options.fix);
        assert!(!res.options.unsafe_fixes);

        // With `--fix`, config `unsafe-fixes = true` activates unsafe fixes.
        let with_fix = parse_check(&["--fix"]).expect("parses");
        let res_fix = resolve_for_test(&with_fix, cfg.clone()).expect("ok");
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
        let res_override = resolve_for_test(&cli_override, cfg.clone()).expect("ok");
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
        let res_ez = resolve_for_test(&ez, cfg.clone()).expect("ok");
        assert_eq!(res_ez.fail_on, None);

        // CLI `--min-severity error` clamps a less severe inherited config `fail-on = "warning"`.
        let stricter_min = parse_check(&["--min-severity", "error"]).expect("parses");
        let res_clamped = resolve_for_test(&stricter_min, cfg).expect("clamps config fail-on");
        assert_eq!(res_clamped.options.min_severity, Severity::Error);
        assert_eq!(res_clamped.fail_on, Some(Severity::Error));

        // Explicit CLI `--fail-on` below configured `min-severity` still errors.
        let cfg_err_min =
            Config::parse_xpx_toml("min-severity = \"error\"\n", Path::new("/proj"), None)
                .expect("valid config");
        let bad_cli_fail = parse_check(&["--fail-on", "warning"]).expect("parses");
        assert!(resolve_for_test(&bad_cli_fail, cfg_err_min).is_err());

        // `select = []` in config selects zero rules (not all rules).
        let empty_select_cfg = Config::parse_xpx_toml("select = []\n", Path::new("/proj"), None)
            .expect("valid config");
        let res_empty = resolve_for_test(&bare, empty_select_cfg).expect("ok");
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
    fn python_version_cli_flag_overrides_config_and_validates() {
        let cfg = Config::parse_xpx_toml(
            r#"
python-version = "3.11"
"#,
            Path::new("/proj"),
            None,
        )
        .expect("valid config");

        let bare = parse_check(&[]).expect("parses");
        let inherited = resolve_for_test(&bare, cfg.clone()).expect("ok");
        assert_eq!(inherited.options.python_version, Some(PythonVersion::PY311));

        let cli_args = parse_check(&["--python-version", "3.12"]).expect("parses");
        let overridden = resolve_for_test(&cli_args, cfg).expect("ok");
        assert_eq!(
            overridden.options.python_version,
            Some(PythonVersion::PY312)
        );

        // Invalid `--python-version` fails cleanly.
        assert!(parse_check(&["--python-version", "3.12.1"]).is_err());
        assert!(parse_check(&["--python-version", "not-a-version"]).is_err());
    }

    #[test]
    fn stdin_and_format_validation_rules() {
        // Default with no paths resolves to CWD.
        let bare = parse_check(&[]).expect("parses");
        assert_eq!(
            resolve_input_mode(&bare).expect("ok"),
            InputMode::DefaultCwd
        );

        // `-` and `--stdin-filename` resolve to Stdin mode.
        let dash_only = parse_check(&["-"]).expect("parses");
        assert_eq!(
            resolve_input_mode(&dash_only).expect("ok"),
            InputMode::Stdin(Path::new("-"))
        );
        let with_name = parse_check(&["--stdin-filename", "src/app.py"]).expect("parses");
        assert_eq!(
            resolve_input_mode(&with_name).expect("ok"),
            InputMode::Stdin(Path::new("src/app.py"))
        );
        let dash_and_name = parse_check(&["-", "--stdin-filename", "src/app.py"]).expect("parses");
        assert_eq!(
            resolve_input_mode(&dash_and_name).expect("ok"),
            InputMode::Stdin(Path::new("src/app.py"))
        );

        // Reject combining `-` with other paths, `--stdin-filename` with disk paths, blank
        // filename, incompatible `--statistics` combinations, or explicit structured `--format`
        // with stdin `--fix`.
        for invalid in [
            vec!["-", "other.py"],
            vec!["--stdin-filename", "src/app.py", "other.py"],
            vec!["--stdin-filename", "   "],
            vec!["-", "--fix", "--statistics"],
            vec!["--stdin-filename", "src/app.py", "--fix", "--statistics"],
            vec!["-", "--fix", "--format", "json"],
            vec!["-", "--fix", "--format", "github"],
            vec!["-", "--fix", "--format", "sarif"],
            vec!["--statistics", "--format", "github"],
            vec!["--statistics", "--format", "sarif"],
        ] {
            let parsed = parse_check(&invalid).expect("clap parses");
            assert!(
                resolve_for_test(&parsed, Config::default()).is_err(),
                "expected error for {invalid:?}"
            );
        }

        // Stdin `--fix` succeeds with `-`, `--stdin-filename`, `--unsafe-fixes`, `--show-fixes`,
        // `--format concise`, and config-inherited structured `format = "sarif"`.
        for valid in [
            vec!["-", "--fix"],
            vec!["--stdin-filename", "src/app.py", "--fix"],
            vec![
                "-",
                "--stdin-filename",
                "src/app.py",
                "--fix",
                "--unsafe-fixes",
                "--show-fixes",
            ],
            vec!["-", "--fix", "--format", "concise"],
        ] {
            let parsed = parse_check(&valid).expect("clap parses");
            let res = resolve_for_test(&parsed, Config::default()).expect("stdin --fix resolves");
            assert!(res.options.fix);
        }
        let sarif_cfg = Config::parse_xpx_toml("format = \"sarif\"\n", Path::new("/proj"), None)
            .expect("valid sarif config");
        let stdin_fix_cfg = parse_check(&["-", "--fix"]).expect("parses");
        let stdin_fix_cfg_res = resolve_for_test(&stdin_fix_cfg, sarif_cfg)
            .expect("config sarif allowed with stdin --fix");
        assert!(stdin_fix_cfg_res.options.fix);
        assert!(!stdin_fix_cfg_res.options.capture_sources);

        // `--format github` and `--format sarif` enable `capture_sources`; `--statistics` disables it.
        for fmt in ["github", "sarif"] {
            let args = parse_check(&["--format", fmt]).expect("parses");
            let res = resolve_for_test(&args, Config::default()).expect("ok");
            assert!(
                res.options.capture_sources,
                "expected capture_sources for {fmt}"
            );
            assert!(
                res.format.is_structured(),
                "expected structured format for {fmt}"
            );
        }

        let stats = parse_check(&["--statistics"]).expect("parses");
        let stats_res = resolve_for_test(&stats, Config::default()).expect("ok");
        assert!(!stats_res.options.capture_sources);

        // `--diff` conflicts with `--fix` and `--statistics` at clap parse time.
        assert!(parse_check(&["--diff", "--fix"]).is_err());
        assert!(parse_check(&["--diff", "--statistics"]).is_err());

        // `--diff` allows `--unsafe-fixes`, stdin, and `--show-fixes`, and disables `capture_sources`.
        let diff_args = parse_check(&[
            "--stdin-filename",
            "src/app.py",
            "--diff",
            "--unsafe-fixes",
            "--show-fixes",
        ])
        .expect("parses");
        let diff_res = resolve_for_test(&diff_args, Config::default()).expect("ok");
        assert_eq!(diff_res.options.fix_output, FixOutput::Diff);
        assert!(!diff_res.options.fix);
        assert!(diff_res.options.unsafe_fixes);
        assert!(!diff_res.options.capture_sources);
    }

    #[test]
    fn jobs_flag_parsing_validates_positive_integers() {
        let omitted = parse_check(&[]).expect("default check parses");
        assert_eq!(omitted.jobs, None);

        let long_jobs = parse_check(&["--jobs", "4"]).expect("--jobs 4 parses");
        assert_eq!(long_jobs.jobs, NonZeroUsize::new(4));

        let short_jobs = parse_check(&["-j", "1"]).expect("-j 1 parses");
        assert_eq!(short_jobs.jobs, NonZeroUsize::new(1));

        for invalid in [
            ["--jobs", "0"],
            ["-j", "0"],
            ["--jobs", "-1"],
            ["--jobs", "abc"],
        ] {
            let err = parse_check(&invalid).expect_err("invalid --jobs must fail");
            assert_eq!(err.exit_code(), i32::from(EXIT_ERROR), "{invalid:?}");
        }

        let max = max_supported_jobs();
        let at_max = max.to_string();
        let parsed_max = parse_check(&["--jobs", &at_max]).expect("--jobs at max must parse");
        assert_eq!(parsed_max.jobs, NonZeroUsize::new(max));

        let above_max = (max + 1).to_string();
        let err = parse_check(&["--jobs", &above_max]).expect_err("--jobs above max must fail");
        assert_eq!(err.exit_code(), i32::from(EXIT_ERROR));
        assert!(
            err.to_string().contains("maximum supported worker count"),
            "unexpected error: {err}"
        );

        let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let single_file = [manifest];
        assert_eq!(
            effective_pure_jobs(NonZeroUsize::new(64), InputMode::Paths(&single_file), false),
            NonZeroUsize::new(1)
        );
        assert_eq!(
            effective_pure_jobs(NonZeroUsize::new(64), InputMode::Paths(&single_file), true),
            NonZeroUsize::new(64)
        );
    }
}
