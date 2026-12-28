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

# Apply safe autofixes in place (also applies unsafe fixes if configured with `unsafe-fixes = true`;
# pass `--no-config --fix` to force safe-only regardless of project config)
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

`xpx check` discovers one configuration file per run by walking upward from the common ancestor of all target paths (or the current working directory for `.`). In each directory, `xpx.toml` takes precedence over `pyproject.toml`. A `pyproject.toml` without a `[tool.xpx]` table is skipped so discovery continues to parent directories. Pass `--config <PATH>` to load a specific `xpx.toml` or `pyproject.toml` (recommended for monorepos and pre-commit hooks that pass files from multiple packages), or `--no-config` to ignore configuration files.

Explicit CLI flags override configured values (`--select` and `--ignore` override their respective config keys independently; pass `--no-config --select ...` to run without project ignores). When CLI `--min-severity` is stricter than a configured `fail-on` (and `--fail-on` is not passed), the inherited `fail-on` threshold is clamped up to `--min-severity`. Unknown keys, invalid rule/pack selectors, unsupported/invalid glob patterns (including leading `/` or `!`), or invalid `python-version` values fail strictly with exit code `2`.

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
# Parsed and validated now; reserved for upcoming type-checked rules (#12).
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
# Parsed and validated now; reserved for upcoming `python/source-derived-name` (#6).
name-paths = ["src", "tests"]
surname-reference-paths = ["src"]
title-acronym-paths = ["src"]
banned-words = ["webel", "mstl"]
surname-directory = "papers"
allowed-names = ["distortion"]
```

- `per-file-ignores` matches project-relative globs (use `./name.py` to anchor a single-segment filename at the project root; bare filenames without `/` match at any depth).
- `[tool.xpx.rules]` overrides severities per rule or pack (`<pack>/<rule>` > `<rule>` > `<pack>`), feeding into `--min-severity`, `--fail-on`, and `--fix`.
- `exclude` replaces the default directory exclusions (`build`, `dist`, `venv`, `.venv`, `__pycache__`, `node_modules`, `site-packages`, `.tox`, `.nox`, `.mypy_cache`, `.pytest_cache`, `.ruff_cache`, `_build`, `buck-out`, `.eggs`, `.git`, `.hg`, `.svn`, etc.) and `extend-exclude` appends to them during directory traversal. Hidden files/directories and `.gitignore` rules are still filtered by the directory walker independently, and explicitly passed file paths or target directories are still checked.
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

Use the wheel-only mirror repository ([`bjoernaagaard/xpx-pre-commit`](https://github.com/bjoernaagaard/xpx-pre-commit)) to run `xpx-check` (or its `xpx` alias) from prebuilt PyPI wheels on supported platforms without a Rust toolchain:

```yaml
repos:
  - repo: https://github.com/bjoernaagaard/xpx-pre-commit
    rev: v0.1.1
    hooks:
      - id: xpx-check
```

Pointing pre-commit directly at `https://github.com/bjoernaagaard/xpx` instead builds `xpx` from source via `maturin` and requires a Rust toolchain.

## Development

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo bench --bench analyzer -- --quick
uv build --wheel
```
