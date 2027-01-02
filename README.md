# xpx

`xpx` analyzes Python files with **674 domain rules across 54 active packs**, plus `xpx/invalid-suppression` and `xpx/unused-suppression` for inline ignores. `xpx` ships as a standalone Rust binary built directly on Astral's Python parser and semantic model. Library packs activate only when a file imports a matching module, so unrelated packs skip the file.

## Installation

Install prebuilt wheels with `uv` or `pip`:

```bash
uv tool install xpx
# or
pip install xpx
```

## Quick start

`xpx check` reads Python files, directories, or stdin (`-`), defaulting to `.`.

```bash
# Check a project
xpx check path/to/project

# Limit worker threads (defaults to RAYON_NUM_THREADS or CPU count)
xpx check -j 4 path/to/project

# Filter by pack or rule ID
xpx check --select pandas,numpy --ignore pandas/plot-kind-argument path/to/project

# Show all findings while failing only on warnings and errors
xpx check --fail-on warning path/to/project

# Report and autofix errors only (default --fail-on matches --min-severity)
xpx check --min-severity error --fix path/to/project

# Report findings without failing on them (syntax and IO errors still fail)
xpx check --exit-zero path/to/project
xpx check --fail-on never path/to/project

# Override or disable project configuration
xpx check --config path/to/xpx.toml path/to/project
xpx check --no-config path/to/project

# Count findings and fixable findings by rule
xpx check --statistics path/to/project
xpx check --statistics --format json path/to/project
```

## Autofixes

`xpx check` marks diagnostics that are eligible for `--fix` with `[*]` (in `pretty`, `concise`, and text `--statistics` output) and prints a footer hint on `stderr` summarizing how many findings are fixable with `--fix` or `--fix --unsafe-fixes`. Setting `unsafe-fixes = false` in config suppresses the unsafe hint; passing `--unsafe-fixes` (even without `--fix`) previews unsafe fixes as `[*]`.

`xpx check --fix` applies safe fixes in place. Add `--unsafe-fixes` (or set `unsafe-fixes = true` in config) to include fixes that can change behavior or need manual review. Pass `--no-config --fix` to apply safe fixes only regardless of project settings.

```bash
xpx check --unsafe-fixes path/to/project
xpx check --fix path/to/project
xpx check --fix --unsafe-fixes path/to/project
xpx check --fix --show-fixes path/to/project
```

- `--show-fixes` prints a per-rule fix count table to `stderr` (sorted by count descending, then rule ID ascending) and renders suggested patches inline in `--format pretty`.
- `xpx check - --stdin-filename <PATH> --fix` writes the fixed source (or original source on syntax errors) to `stdout` and sends remaining findings, fix summaries, and errors to `stderr`. Passing `--statistics` or `--format json` with stdin `--fix` exits with code `2`.

## Inspect rules

```bash
xpx rules
xpx rules --format json
xpx rules --pack pandas --severity warning --fixable
```

## Output formats and severity

`xpx check` supports `pretty` (default), `concise` (alias `compact`), and `json`.

```bash
xpx check --format json path/to/project
xpx check --format concise path/to/project
```

- `--min-severity <error|warning|info|hint>` sets the lowest finding severity to report and autofix (default: `hint`).
- `--fail-on <error|warning|info|hint|never>` sets the lowest post-fix severity that triggers exit code `1` (default: `--min-severity`).
- `--format json` writes a JSON array (`[]` on clean runs). Each item sets `"kind"` to `"diagnostic"`, `"syntax-error"`, `"io-error"`, or `"fix-warning"`.
- `--statistics` prints per-rule finding counts with Ruff-style `[*]` / `[-]` / `[ ]` eligibility markers in text mode, or per-rule counts and total `fixable` counts in JSON.

## Configuration

`xpx check` resolves tool settings once per run by walking upward from the common ancestor of all target paths (or `.`). `xpx.toml` takes precedence over `pyproject.toml` in each directory. `xpx check` skips any `pyproject.toml` lacking `[tool.xpx]`.

Pass `--config <PATH>` to load a specific `xpx.toml` or `pyproject.toml`, or `--no-config` to ignore config files. CLI flags override matching config keys independently.

Example `pyproject.toml` (in `xpx.toml`, drop the `tool.xpx.` prefix):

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

[tool.xpx.per-file-ignores]
"tests/**" = ["python/hasattr-probe"]
"__init__.py" = ["python/import-alias"]

[tool.xpx.rules]
"python" = "info"
"pandas/apply-pd-series" = "error"

[tool.xpx.references]
# Empty list disables `python/citation-outside-references`.
citation-paths = ["src"]
```

## Inline suppressions

Silence a single finding inline with `# xpx: ignore[<pack>/<rule>]`.

```python
import pandas as pd

df["pair"].apply(pd.Series)  # xpx: ignore[pandas/apply-pd-series] -- legacy caller
import typing as typing  # noqa: PLC0414  # xpx: ignore[python/import-alias]
```

- Separate multiple rule IDs with commas inside `[...]`. Full `<pack>/<rule>` IDs or unambiguous bare rule names work.
- Invalid directives emit `xpx/invalid-suppression`; unused or duplicate directives emit `xpx/unused-suppression`.

## Exit codes

| Code | Meaning |
|---:|---|
| `0` | Clean run: no syntax errors, no IO errors, and no remaining findings at or above `--fail-on` |
| `1` | Python syntax errors or remaining findings meeting `--fail-on` |
| `2` | CLI usage, configuration, or IO error |

## Rule packs

`xpx rules --format json` lists 676 entries: 674 domain rules across 54 active packs plus 2 inline suppression checks (`xpx`). The `optimize`, `python`, and `xpx` packs run without imports.

| Pack | Rules | Pack | Rules | Pack | Rules |
|---|---:|---|---:|---|---:|
| `aiohttp` | 2 | `lightgbm` | 5 | `pytest` | 4 |
| `arch` | 13 | `linearmodels` | 24 | `python` | 60 |
| `asyncio` | 2 | `mapie` | 14 | `quantile_forest` | 4 |
| `category_encoders` | 16 | `mlforecast` | 4 | `scipy` | 44 |
| `coreforecast` | 3 | `model_diagnostics` | 5 | `shap` | 10 |
| `cvxpy` | 8 | `multiprocessing` | 3 | `skfolio` | 7 |
| `dagster` | 5 | `numba` | 1 | `sklearn` | 49 |
| `dask` | 1 | `numpy` | 68 | `sklego` | 24 |
| `dspy` | 11 | `optbinning` | 6 | `skore` | 5 |
| `effector` | 8 | `optimize` | 3 | `skrub` | 6 |
| `fastapi` | 2 | `optuna` | 5 | `statsforecast` | 1 |
| `feature_engine` | 6 | `optuna_integration` | 7 | `statsmodels` | 6 |
| `fippy` | 7 | `pandas` | 128 | `tslearn` | 8 |
| `glum` | 6 | `plotly` | 11 | `utilsforecast` | 2 |
| `hamilton` | 1 | `polars` | 11 | `venn_abers` | 5 |
| `hierarchicalforecast` | 1 | `pyarrow` | 3 | `xgboost` | 6 |
| `httpx` | 5 | `pydantic` | 2 | `xpx` | 2 |
| `interpret` | 5 | `pymc` | 7 |  |  |
| `joblib` | 1 | `pymoo` | 23 |  |  |

## Development

```bash
cargo fmt --all -- --check
rustfmt --edition 2024 --check src/rules/*/mod.rs
cargo clippy --all-targets -- -D warnings
XPX_REQUIRE_GOLDEN=1 cargo test
CARGO_PROFILE_RELEASE_PANIC=abort cargo build --release
```
