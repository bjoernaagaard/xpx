# xpx

`xpx` is a standalone Python static analyzer written in Rust on Astral's `ruff_python_parser` and `ruff_python_semantic` crates. `xpx` ships 558 rules across 35 active packs covering Python and scientific libraries such as `pandas` and `numpy`. Each library pack runs only when a file imports one of its root modules, keeping analysis fast on unrelated files.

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

# Preview autofixes as a unified diff without modifying files on disk
xpx check --diff path/to/project
xpx check --diff --unsafe-fixes path/to/project

# Show a per-rule summary of applied or previewed fixes (and suggested fix patches in pretty output)
xpx check --fix --show-fixes path/to/project
xpx check --diff --show-fixes path/to/project
xpx check --show-fixes path/to/project

# Preview or apply autofixes for code piped on stdin using a virtual path for config/per-file-ignores
xpx check --diff --stdin-filename src/app.py < src/app.py
xpx check --fix - --stdin-filename src/app.py < src/app.py

# Filter by pack or rule ID
xpx check --select pandas,numpy --ignore pandas/plot-kind-argument path/to/project

# Surface all findings while failing CI only on warnings and errors
xpx check --fail-on warning path/to/project

# Emit and autofix only errors (default `--fail-on` matches `--min-severity`)
xpx check --min-severity error --fix path/to/project

# Report findings without failing on diagnostics (syntax and IO errors still fail)
xpx check --exit-zero path/to/project
xpx check --fail-on never path/to/project

# Emit machine-readable JSON, SARIF 2.1.0, GitHub workflow annotations, or concise output (`--format compact` is an alias)
xpx check --format json path/to/project
xpx check --format sarif path/to/project
xpx check --format github path/to/project
xpx check --format concise path/to/project

# Use an explicit configuration file or ignore project configuration
xpx check --config path/to/xpx.toml path/to/project
xpx check --no-config path/to/project

# List all registered rules
xpx rules
```

`--min-severity <error|warning|info|hint>` controls which diagnostics `xpx check` reports and autofixes (default: `hint`). `--fail-on <error|warning|info|hint|never>` sets the minimum post-fix severity that triggers exit code `1` (default: `--min-severity`, so `xpx check` fails on any diagnostic unless overridden). Passing `--fail-on` below `--min-severity` or combining `--exit-zero` with `--fail-on` returns exit code `2`.

`--diff` runs the exact same converged, validated autofix pipeline in memory without writing to disk, printing deterministic unified diffs (`--- <path>` / `+++ <path>`) to `stdout` sorted by file path (overriding `--format`). It conflicts with `--fix` and `--statistics` (exit code `2`), honors `--unsafe-fixes`, `--min-severity`, `--fail-on`, `--exit-zero`, and `--stdin-filename`, and exits `1` when previewed changes or remaining diagnostics meet `--fail-on` (so advisory-only diffs below `--fail-on` print without failing CI).

`--show-fixes` prints a deterministic per-rule summary of applied (`--fix`) or previewed (`--diff`) fixes to `stderr` (sorted by count descending, then rule ID ascending) without corrupting `--diff`, `--format json`, `--format sarif`, `--format github`, or stdin `--fix` `stdout`, and renders suggested fix patches in `--format pretty` output.

`xpx check - --stdin-filename <PATH> --fix` (with optional `--unsafe-fixes`) runs the in-memory autofix pipeline without writing to disk and writes only the fixed (or unchanged, including on syntax errors) Python source to `stdout`, sending any remaining diagnostics, fix summaries, syntax errors, and IO errors to `stderr`. Explicit `--format json|sarif|github` and `--statistics` fail with exit code `2` alongside stdin `--fix`, while a structured `format` inherited from config falls back to concise diagnostics on `stderr`.

`--format json` writes a JSON array (`[]` on clean runs) whose elements carry a `"kind"` of `"diagnostic"`, `"syntax-error"`, `"io-error"`, or `"fix-warning"`. Fixable diagnostics include a `"fix"` object with `"applicability"` (`"safe"`, `"unsafe"`, or `"display-only"`) and `"edits"` (`[{ "start", "end", "location": { "line", "column" }, "end_location": { "line", "column" }, "content" }]`).

`--format sarif` writes an OASIS SARIF 2.1.0 JSON log (`columnKind: "unicodeCodePoints"`) with deduplicated `tool.driver.rules`, deterministically sorted `results` carrying RFC 3986 artifact URIs, 1-based line/column spans, and stable `primaryLocationLineHash` fingerprints, plus syntax, IO, and autofix notifications under `runs[0].invocations[0].toolExecutionNotifications`.

### Configuration

`xpx check` discovers one configuration file per run by walking upward from the common ancestor of all target paths (or the current working directory for `.`). In each directory, `xpx.toml` takes precedence over `pyproject.toml`. A `pyproject.toml` without a `[tool.xpx]` table is skipped for tool settings so discovery continues to parent directories, while automatic `[project].dependencies` floors are resolved per file from each file's nearest Python project boundary (`pyproject.toml` defining `[project]`, `[tool.poetry]`, or `[build-system]`, stopping at malformed `pyproject.toml`, `setup.cfg`, or `setup.py`) so parent packages never leak higher floors into nested subpackages. Pass `--config <PATH>` to load a specific `xpx.toml` or a `pyproject.toml` containing `[tool.xpx]` (recommended for monorepos and pre-commit hooks that pass files from multiple packages), or `--no-config` to ignore configuration files and project dependency metadata.

Explicit CLI flags override configured values (`--select` and `--ignore` override their respective config keys independently; pass `--no-config --select ...` to run without project ignores). When CLI `--min-severity` is stricter than a configured `fail-on` (and `--fail-on` is not passed), the inherited `fail-on` threshold is clamped up to `--min-severity`. Unknown keys, invalid rule/pack selectors, unsupported/invalid glob patterns (including leading `/` or `!`), invalid `python-version` values, or invalid `[tool.xpx.library-versions]` specifiers fail strictly with exit code `2`.

Example `pyproject.toml` (in `xpx.toml`, omit the `tool.xpx.` prefix and place keys at the top level):

```toml
[project]
requires-python = ">=3.11"
# Unconditional PEP 508 lower bounds here (`>=`, `==`, `~=`, `>`) automatically unlock
# version-gated Safe autofixes when they provably satisfy a replacement's minimum version.
dependencies = [
    "numpy>=2.0",
    "pandas>=3.0",
    "scikit-learn>=1.8",
]

[tool.xpx]
select = ["pandas", "numpy", "python"]
ignore = ["pandas/plot-kind-argument"]
min-severity = "hint"
fail-on = "warning"
unsafe-fixes = false
format = "pretty"
# `exclude` replaces default directory excludes; `extend-exclude` appends to them.
extend-exclude = ["generated/**"]
# Target minimum Python version (also used to evaluate `python_version` dependency markers).
python-version = "3.12"
python = ".venv/bin/python"

[tool.xpx.library-versions]
# Optional per-package overrides taking precedence over `[project].dependencies`.
# Accepts PEP 440 specifier lists (`">=6.4"`, `">=2.0, <3.0"`, `"<3.0"`) or bare floors (`"6.4"`).
pymc = ">=6.4"

[tool.xpx.per-file-ignores]
"tests/**" = ["python/hasattr-probe"]
"__init__.py" = ["python/import-alias"]

[tool.xpx.rules]
"python" = "info"
"pandas/apply-pd-series" = "error"

[tool.xpx.references]
# Default empty list disables `python/citation-outside-references`.
citation-paths = ["src"]
# Project-wide source-word collection for `python/source-derived-name` (off until at least one source word is configured).
name-paths = ["src", "tests"]
surname-reference-paths = ["src"]
title-acronym-paths = ["src"]
banned-words = ["webel", "mstl"]
surname-directory = "papers"
allowed-names = ["distortion"]
```

- **Declared library version floors (`[project].dependencies` and `[tool.xpx.library-versions]`):** Version-gated autofixes remain conservatively `Unsafe` by default so `--fix` never rewrites code to an API unavailable on older supported releases. When a file's nearest Python project boundary (`pyproject.toml` defining `[project]`/`[tool.poetry]`/`[build-system]`, stopping at malformed `pyproject.toml`, `setup.cfg`, or `setup.py`) declares `[project].dependencies`, or `[tool.xpx.library-versions]` (`[library-versions]` in `xpx.toml`) specifies an explicit override with a satisfiable lower bound (`>=`, exact `==`, `~=`, `>`; wildcard `==3.0.*` has lower bound `3.0.dev0` and stays conservative against `3.0`) that provably satisfies a replacement's minimum version—and all non-version safety invariants hold—`xpx` promotes that edit to `Safe`. Package names are normalized per PEP 503 with import-root aliases (`sklearn` -> `scikit-learn`, `sklego` -> `scikit-lego`, `hamilton` -> `sf-hamilton`). Lockfiles (`uv.lock`, `poetry.lock`, `requirements.lock`) and installed environments are never read as minimum support floors, and requirements gated by unproven or malformed environment markers are ignored conservatively.
- `per-file-ignores` matches project-relative globs (use `./name.py` to anchor a single-segment filename at the project root; bare filenames without `/` match at any depth).
- `[tool.xpx.rules]` overrides severities per rule or pack (`<pack>/<rule>` > `<rule>` > `<pack>`), feeding into `--min-severity`, `--fail-on`, and `--fix`.
- `exclude` replaces the default directory exclusions (`build`, `dist`, `venv`, `.venv`, `__pycache__`, `node_modules`, `site-packages`, `.tox`, `.nox`, `.mypy_cache`, `.pytest_cache`, `.ruff_cache`, `_build`, `buck-out`, `.eggs`, `.git`, `.hg`, `.svn`, etc.) and `extend-exclude` appends to them during directory traversal. Hidden files/directories and `.gitignore` rules are still filtered by the directory walker independently, and explicitly passed file paths or target directories are still checked.
- `python/citation-outside-references` stays disabled by default until `[tool.xpx.references].citation-paths` lists project-relative files or directories to check.
- `python/source-derived-name` stays disabled by default until at least one source word is collected from `banned-words`, immediate `<surname><4-digit-year>...` subdirectories of `surname-directory`, quoted title acronyms in numpydoc `References` sections under `title-acronym-paths`, or NFKD ASCII-folded first-author surnames under `surname-reference-paths`. Reference sources are collected project-wide from the config root even when checking a single file. Without `name-paths`, the rule checks the project; `allowed-names` (case-insensitive) exempts both exact identifiers/`Literal[...]` values and derived source words.

### Inline Suppressions

Suppress individual diagnostics inline with `# xpx: ignore[<pack>/<rule>]` (Ruff-safe — avoids `# noqa` / `RUF105` conflicts and coexists with `# type: ignore[...]` and `# noqa: ...`):

```python
df["pair"].apply(pd.Series)  # xpx: ignore[pandas/apply-pd-series] -- legacy caller
import typing as typing  # noqa: PLC0414  # xpx: ignore[python/import-alias]
```

- Multiple rule IDs are comma-separated inside `[...]`. Full `<pack>/<rule>` IDs are recommended; unambiguous bare rule names are also accepted, while ambiguous bare names, pack names, meta-rules, unknown rule IDs, and malformed or unknown `# xpx:` directives emit `xpx/invalid-suppression` (warning).
- Unused or duplicate suppressions for active, enabled rules emit `xpx/unused-suppression` (warning). Suppressions for rules disabled via `--select`, `--ignore`, `per-file-ignores`, or inactive reference configuration are not reported as unused.
- Suppressions match on a diagnostic's start or end line (including backslash continuation lines and the closing line of multiline strings that enclose or open on that line) and prevent both reporting and `--fix` rewrites.
- `xpx/unused-suppression` and `xpx/invalid-suppression` can be silenced with `ignore` / `per-file-ignores` (or `xpx`) and adjusted in `[tool.xpx.rules]`.

### Exit codes

| Code | Meaning |
|---:|---|
| `0` | No syntax errors, IO errors, or remaining diagnostics (or previewed `--diff` fixes) at or above `--fail-on` |
| `1` | Python syntax errors, remaining diagnostics meeting `--fail-on`, or previewed `--diff` fixes meeting `--fail-on` |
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
| `linearmodels` | 24 | `python` | 43 | | |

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
