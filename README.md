# xpx

`xpx` is a standalone Python static analyzer written in Rust on Astral's `ruff_python_parser` and `ruff_python_semantic` crates. `xpx` ships 557 rules across 35 active packs covering Python and scientific libraries such as `pandas` and `numpy`. Each library pack runs only when a file imports one of its root modules, keeping analysis fast on unrelated files.

## Installation

```bash
uv tool install xpx
# or
pip install xpx
```

To build a wheel locally from source (requires Rust `1.101`):

```bash
uv build --wheel
```

## Usage

```bash
# Check files or directories
xpx check path/to/project

# Apply safe autofixes in place
xpx check --fix path/to/project

# Include unsafe autofixes
xpx check --fix --unsafe-fixes path/to/project

# Filter by pack or rule ID
xpx check --select pandas,numpy --ignore pandas/plot-kind-argument path/to/project

# Surface all findings while failing CI only on warnings and errors
xpx check --fail-on warning path/to/project

# Emit and autofix only errors (default `--fail-on` matches `--min-severity`)
xpx check --min-severity error --fix path/to/project

# Report findings without failing on diagnostics (syntax and IO errors still fail)
xpx check --exit-zero path/to/project
xpx check --fail-on never path/to/project

# Emit machine-readable JSON or concise output (`--format compact` is accepted as an alias)
xpx check --format json path/to/project
xpx check --format concise path/to/project

# Use an explicit configuration file or ignore project configuration
xpx check --config path/to/xpx.toml path/to/project
xpx check --no-config path/to/project

# List all registered rules
xpx rules
```

`--min-severity <error|warning|info|hint>` controls which diagnostics `xpx check` reports and autofixes (default: `hint`). `--fail-on <error|warning|info|hint|never>` sets the minimum post-fix severity that triggers exit code `1` (default: `--min-severity`, so `xpx check` fails on any diagnostic unless overridden). Passing `--fail-on` below `--min-severity` or combining `--exit-zero` with `--fail-on` returns exit code `2`.

`--format json` writes a JSON array (`[]` on clean runs) whose elements carry a `"kind"` of `"diagnostic"`, `"syntax-error"`, `"io-error"`, or `"fix-warning"`.

### Configuration

`xpx check` discovers project configuration automatically by walking upward from the target paths (or the current working directory for `.`). In each directory, `xpx.toml` takes precedence over `pyproject.toml`. A `pyproject.toml` without a `[tool.xpx]` table is skipped so discovery continues to parent directories. Pass `--config <PATH>` to load a specific `xpx.toml` or `pyproject.toml`, or `--no-config` to ignore configuration files.

CLI flags explicitly passed on the command line override configured values. Unknown keys, invalid rule/pack selectors, invalid glob patterns, or invalid `python-version` values fail strictly with exit code `2`.

Example `pyproject.toml` (in `xpx.toml`, omit the `tool.xpx.` prefix and place keys at the top level):

```toml
[tool.xpx]
select = ["pandas", "numpy", "python"]
ignore = ["pandas/plot-kind-argument"]
min-severity = "hint"
fail-on = "warning"
unsafe-fixes = false
format = "pretty"
# `exclude` replaces default directory excludes; `extend-exclude` appends to them.
extend-exclude = ["generated/**"]
python-version = "3.12"
python = ".venv/bin/python"

[tool.xpx.per-file-ignores]
"tests/**" = ["python/hasattr-probe"]
"__init__.py" = ["python/import-alias"]

[tool.xpx.rules]
"python" = "info"
"pandas/apply-pd-series" = "error"

[tool.xpx.references]
# Default empty list disables `python/citation-outside-references`.
citation-paths = ["src"]
name-paths = ["src", "tests"]
surname-reference-paths = ["src"]
title-acronym-paths = ["src"]
banned-words = ["webel", "mstl"]
surname-directory = "papers"
allowed-names = ["distortion"]
```

- `per-file-ignores` matches globs against paths relative to the configuration file's directory (and against filenames when the pattern contains no `/`).
- `[tool.xpx.rules]` overrides severities per rule or pack (`<pack>/<rule>` > `<rule>` > `<pack>`), feeding into `--min-severity`, `--fail-on`, and `--fix`.
- `exclude` and `extend-exclude` apply during directory traversal; explicitly passed file paths are still checked.
- `python/citation-outside-references` stays disabled by default until `[tool.xpx.references].citation-paths` lists project-relative files or directories to check.

### Exit codes

| Code | Meaning |
|---:|---|
| `0` | No syntax errors, IO errors, or remaining diagnostics at or above `--fail-on` |
| `1` | Python syntax errors, or remaining diagnostics meeting `--fail-on` |
| `2` | CLI usage, configuration, or IO error (including unsupported `.ipynb` inputs) |

## Rule Packs

`python` runs on every file. Every other pack activates only when a file imports a matching root module.

| Pack | Rules | Pack | Rules | Pack | Rules |
|---|---:|---|---:|---|---:|
| `arch` | 13 | `mapie` | 14 | `quantile_forest` | 4 |
| `category_encoders` | 16 | `model_diagnostics` | 5 | `scipy` | 41 |
| `cvxpy` | 3 | `numpy` | 63 | `shap` | 10 |
| `dspy` | 11 | `optbinning` | 6 | `skfolio` | 1 |
| `effector` | 8 | `optuna` | 4 | `sklearn` | 43 |
| `feature_engine` | 6 | `optuna_integration` | 7 | `sklego` | 23 |
| `fippy` | 7 | `pandas` | 125 | `skore` | 5 |
| `glum` | 6 | `plotly` | 11 | `skrub` | 6 |
| `hamilton` | 1 | `polars` | 2 | `tslearn` | 8 |
| `interpret` | 5 | `pymc` | 7 | `venn_abers` | 5 |
| `lightgbm` | 1 | `pymoo` | 23 | `xgboost` | 1 |
| `linearmodels` | 24 | `python` | 42 | | |

## Pre-commit

The repository defines `xpx-check` and `xpx` hooks in `.pre-commit-hooks.yaml`:

```yaml
repos:
  - repo: https://github.com/bjoernaagaard/xpx
    rev: v0.1.0
    hooks:
      - id: xpx-check
```

Pointing pre-commit at the source repository builds `xpx` via `maturin` and requires a Rust toolchain.

## Development

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo bench --bench analyzer -- --quick
uv build --wheel
```
