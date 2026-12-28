# xpx

`xpx` checks Python code with **604 analysis rules across 41 active packs**, plus two `xpx` rules that check inline suppressions. It runs as a standalone Rust binary built on Astral's Python parser and semantic model. Library packs run only when a file imports a matching module.

## Installation

```bash
uv tool install xpx
# or
pip install xpx
```

The 0.2.0 PyPI wheels contain only the pure analyzer. It uses syntax and name resolution without running a type checker. CI caps the stripped Linux release binary at 12 MiB. There is no `xpx[typed]` extra.

From a source checkout with Rust `1.101`, you can build a wheel or install the experimental `typed` build. The Cargo feature includes Astral's ty infrastructure. No rules require it in 0.2.0.

```bash
uv build --wheel
# or
cargo install --path . --features typed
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

# Use a virtual path for config and per-file ignores when reading stdin
xpx check - --stdin-filename src/app.py < src/app.py
xpx check --diff - --stdin-filename src/app.py < src/app.py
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

# Count findings and fixable findings by rule
xpx check --statistics path/to/project
xpx check --statistics --format json path/to/project
```

### Find rules

```bash
xpx rules
xpx rules --format json
xpx rules --pack pandas --severity warning --fixable
xpx rule pandas/apply-pd-series
xpx rule pandas/apply-pd-series --format json
```

Combine `--pack`, `--severity` (exact default severity) and `--fixable` to narrow the catalog. `--fixable` includes rules that offer unsafe fixes. Use `xpx rule <id>` to inspect a rule's summary, default severity, fix safety and type requirements.

### Output and CI

Use `--format github` for GitHub Actions annotations. For a count by rule, use `--statistics` with text or JSON output. Counts include the number of findings with a suggested fix, even if the fix is unsafe.

`--min-severity <error|warning|info|hint>` controls which diagnostics `xpx check` reports and autofixes (default: `hint`). `--fail-on <error|warning|info|hint|never>` sets the minimum post-fix severity that triggers exit code `1` (default: `--min-severity`, so `xpx check` fails on any diagnostic unless overridden). Passing `--fail-on` below `--min-severity` or combining `--exit-zero` with `--fail-on` returns exit code `2`.

`--diff` runs the exact same converged, validated autofix pipeline in memory without writing to disk, printing deterministic unified diffs (`--- <path>` / `+++ <path>`) to `stdout` sorted by file path (overriding `--format`). It conflicts with `--fix` and `--statistics` (exit code `2`), honors `--unsafe-fixes`, `--min-severity`, `--fail-on`, `--exit-zero`, and `--stdin-filename`, and exits `1` when previewed changes or remaining diagnostics meet `--fail-on` (so advisory-only diffs below `--fail-on` print without failing CI).

`--show-fixes` prints a deterministic per-rule summary of applied (`--fix`) or previewed (`--diff`) fixes to `stderr` (sorted by count descending, then rule ID ascending) without corrupting `--diff`, `--format json`, `--format sarif`, `--format github`, or stdin `--fix` `stdout`, and renders suggested fix patches in `--format pretty` output.

`xpx check - --stdin-filename <PATH> --fix` (with optional `--unsafe-fixes`) runs the in-memory autofix pipeline without writing to disk and writes only the fixed (or unchanged, including on syntax errors) Python source to `stdout`, sending any remaining diagnostics, fix summaries, syntax errors, and IO errors to `stderr`. Explicit `--format json|sarif|github` and `--statistics` fail with exit code `2` alongside stdin `--fix`, while a structured `format` inherited from config falls back to concise diagnostics on `stderr`.

Without `--baseline` or `--since`, `--format json` writes a JSON array (`[]` on clean runs) whose elements carry a `"kind"` of `"diagnostic"`, `"syntax-error"`, `"io-error"`, or `"fix-warning"`. Fixable diagnostics include a `"fix"` object with `"applicability"` (`"safe"`, `"unsafe"`, or `"display-only"`) and `"edits"` (`[{ "start", "end", "location": { "line", "column" }, "end_location": { "line", "column" }, "content" }]`).

`--format sarif` writes an OASIS SARIF 2.1.0 JSON log (`columnKind: "unicodeCodePoints"`) with deduplicated `tool.driver.rules`, deterministically sorted `results` carrying RFC 3986 artifact URIs, 1-based line/column spans, and stable `primaryLocationLineHash` fingerprints, plus syntax, IO, and autofix notifications under `runs[0].invocations[0].toolExecutionNotifications`.

### Gate new findings in CI

Use a Git commit available in your checkout, or save a baseline for use without Git.

```bash
# Compare the working tree with the merge base of the PR
xpx check --since "$(git merge-base origin/main HEAD)" --fail-on warning

# Record existing findings once, then check against the committed file
xpx check --write-baseline xpx-baseline.json
xpx check --baseline xpx-baseline.json --prune-baseline
```

`--since <GIT_REF>` uses the installed Git executable. It compares current files, including staged, unstaged and untracked code, with the specified commit. It follows Git renames from eligible source paths and counts findings in deleted files as resolved. Use `git mv` or stage the destination so Git can detect a rename. If Git reports a deletion and addition, such as after staging a large edit alongside a move, the destination counts as new. Additional copies count as new files. Invalid historical Python or notebook content supplies no matches. Files that fail to parse today still fail the check and cannot resolve previous findings. It checks whole files, so changing an import can flag a call on an untouched line. Both sides use the current rule settings and path filters. A missing commit or repository exits with code `2`.

When you check a symbolic link explicitly, path filters use the spelling you passed. A newly added link can match findings in its target if a repository walk would have included that file at the commit. Retargeting an existing link compares the old and new selections. If you check just that link, findings in files that left the selection count as resolved and findings in files that entered it count as new. Include both directories to compare both sets of files across revisions.

Git applies configured checkout filters when reading historical content. If `.gitattributes` changed, use a Git version that supports `GIT_ATTR_SOURCE` to apply the commit’s attributes. Git LFS may download missing objects. Tracked reference docstrings come from the corresponding revision. Both sides use current reference paths, so moving a reference directory and updating its config together can flag existing names. For explicitly configured ignored files, submodule references and paths outside the repository, both sides use the current files when the configured target stays the same. Both sides use today's `surname-directory` inventory. To catch findings caused solely by adding a directory there, compare against a saved baseline. Check Git submodules separately in their own repositories.

`--write-baseline <PATH>` saves the visible findings as sorted, versioned JSON and exits with code `0` even when it records findings. Syntax or I/O errors prevent the write. Paths use forward slashes relative to the Git root, then the config root if it contains all targets. Otherwise they use the working directory if it contains all targets, or their common directory. Use the same root and rule selection when comparing. Each occurrence matches once by path, rule, enclosing class and function names, and a hash of the diagnostic snippet. Counts are separate for each effective severity, so an existing warning cannot hide a new error. Saved entries retain the original rule severity and use current severity overrides when compared. Whole-definition findings use the declaration header so unrelated body edits preserve matches. Body-sensitive findings such as repeated blocks and element-wise loops include the code inside. Moving a function within a file or adding a comment inside a call preserves matches. Adding another identical finding in that function counts as new. Notebook code cells share one module.

`--baseline <PATH>` and `--since` report only new diagnostics. The usual `--min-severity`, `--fail-on` and `--exit-zero` settings apply. Syntax and I/O errors always surface. Use one of these modes or `--write-baseline` at a time, with files on disk and without `--fix` or `--diff`.

`--prune-baseline` requires `--baseline` and **only warns** about unmatched entries in the checked scope. To remove them, review new findings first, then rerun `--write-baseline` on the full project. This replaces the entire baseline and accepts any new findings.

Text summaries report new, unchanged and resolved counts. With either comparison, JSON returns `{"summary":{"new":1,"unchanged":2,"resolved":0},"diagnostics":[...]}`. Add `--statistics` to replace `diagnostics` with `statistics`. A stale baseline warning appears in `summary.warning`. SARIF puts these fields in `runs[0].properties` and GitHub Actions emits a notice and any warning.

For optional SARIF workflows, use reviewdog for PR annotations or SARIF Multitool for log processing. Run the native comparison first for rename tracking, duplicate counts by function and findings on unchanged lines.

### Jupyter notebooks

`xpx check` analyzes `.ipynb` files (nbformat 4) passed directly, found in a directory or read from stdin with `--stdin-filename <NAME>.ipynb`.

- **Scope:** All Python cells are checked together, so `import pandas as pd` in cell 1 applies to cell 8. IPython magics and shell escapes are understood. Cells in other languages are skipped, as are cells with a magic that Ruff does not treat as Python, such as `%%bash` or `%%memit`. A notebook is skipped if its metadata names another language, or has a `kernelspec` without a `language` and no `language_info`.
- **Read-only:** `--fix` and `--diff` never modify a notebook. They report an `io-error` for each notebook and exit with code `2`, while Python files in the same run are still processed. To fix a directory that contains notebooks, add `extend-exclude = ["*.ipynb"]`. Exclude patterns are case-sensitive, so `.IPYNB` files need their own pattern. Notebook findings do not include suggested fixes.
- **Rules:** `python/import-side-effect` and `python/vague-module-name` do not run on notebooks because they are not imported.

Locations use `cell N:line:column`. `N` counts all cells from 1, including Markdown cells, and lines restart in each cell.

| Format | Notebook location |
|---|---|
| `pretty`, `concise` | `notebook.ipynb:cell 4:3:9` |
| `json` | `cell` and, if stored in the file, `cell_id`. `line`, `column`, `start` and `end` are relative to the cell. |
| `sarif` | `logicalLocations` names the cell and `locations[].properties` holds the exact position. For findings, `region` points to the start of the file because SARIF regions describe the notebook's JSON text. |
| `github` | In the message only, because annotations cannot target a cell. |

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

### Minimum library versions

Some fixes introduce APIs that older releases lack. For example, replacing `np.trapz` with `np.trapezoid` requires NumPy 2.0. A version-gated fix stays unsafe unless the declared minimum supports the replacement and the fix passes all other safety checks.

`xpx` reads `[project].dependencies` from the nearest Python project for each file. It does not infer minimums from `requirements.txt`, lockfiles or installed packages.

To override a minimum or declare one from `requirements.txt`, use your existing configuration file. In `pyproject.toml`, add the package under `[tool.xpx.library-versions]`. A separate `xpx.toml` takes precedence over all `[tool.xpx]` settings in the same directory. If you use `xpx.toml`, write the override this way.

```toml
[library-versions]
numpy = ">=2.0"
```

A satisfiable lower bound can come from `>=`, `==`, `~=` or `>`. A wildcard like `==3.0.*` includes prereleases and cannot establish a floor of `3.0`. Dependencies with unproven markers are ignored. Names follow PEP 503 normalization and accept aliases such as `sklearn` for `scikit-learn`, `sklego` for `scikit-lego` and `hamilton` for `sf-hamilton`.

### File selection, severity and references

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
| `2` | CLI usage, configuration, or IO error (including malformed notebooks, or `--fix`/`--diff` on a notebook) |

## Rule Packs

`xpx rules --format json` lists 606 entries, including the two suppression checks. The `python` and `xpx` packs need no imports. Of the 44 declared packs, only `feature-engineering` and `time-series` have no rules.

| Pack | Rules | Pack | Rules | Pack | Rules |
|---|---:|---|---:|---|---:|
| `arch` | 13 | `mapie` | 14 | `scipy` | 41 |
| `category_encoders` | 16 | `mlforecast` | 4 | `shap` | 10 |
| `coreforecast` | 3 | `model_diagnostics` | 5 | `skfolio` | 7 |
| `cvxpy` | 8 | `numpy` | 63 | `sklearn` | 46 |
| `dspy` | 11 | `optbinning` | 6 | `sklego` | 24 |
| `effector` | 8 | `optuna` | 5 | `skore` | 5 |
| `feature_engine` | 6 | `optuna_integration` | 7 | `skrub` | 6 |
| `fippy` | 7 | `pandas` | 125 | `statsforecast` | 1 |
| `glum` | 6 | `plotly` | 11 | `statsmodels` | 6 |
| `hamilton` | 1 | `polars` | 6 | `tslearn` | 8 |
| `hierarchicalforecast` | 1 | `pymc` | 7 | `utilsforecast` | 2 |
| `interpret` | 5 | `pymoo` | 23 | `venn_abers` | 5 |
| `lightgbm` | 5 | `python` | 43 | `xgboost` | 6 |
| `linearmodels` | 24 | `quantile_forest` | 4 | `xpx` | 2 |

## Pre-commit

Use the wheel-only mirror repository ([`bjoernaagaard/xpx-pre-commit`](https://github.com/bjoernaagaard/xpx-pre-commit)) to run `xpx-check` (or its `xpx` alias) from prebuilt PyPI wheels on supported platforms without a Rust toolchain:

```yaml
repos:
  - repo: https://github.com/bjoernaagaard/xpx-pre-commit
    rev: v0.2.0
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
