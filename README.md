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

# List all registered rules
xpx rules
```

`--min-severity <error|warning|info|hint>` controls which diagnostics `xpx check` reports and autofixes (default: `hint`). `--fail-on <error|warning|info|hint|never>` sets the minimum post-fix severity that triggers exit code `1` (default: `--min-severity`, so `xpx check` fails on any diagnostic unless overridden). Passing `--fail-on` below `--min-severity` or combining `--exit-zero` with `--fail-on` returns exit code `2`.

`--format json` writes a JSON array (`[]` on clean runs) whose elements carry a `"kind"` of `"diagnostic"`, `"syntax-error"`, `"io-error"`, or `"fix-warning"`.

### Exit codes

| Code | Meaning |
|---:|---|
| `0` | No syntax errors, IO errors, or remaining diagnostics at or above `--fail-on` |
| `1` | Python syntax errors, or remaining diagnostics meeting `--fail-on` |
| `2` | CLI usage error or IO error (including unsupported `.ipynb` inputs) |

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
