# xpx

`xpx` analyzes Python files and Jupyter notebooks with **608 domain rules across 42 active packs**, plus `xpx/invalid-suppression` and `xpx/unused-suppression` for inline ignores. `xpx` ships as a standalone Rust binary built on Astral's Python parser and semantic model. Library packs activate only when a file imports a matching module, so unrelated packs skip the file.

```mermaid
flowchart LR
    Input["Python files, .ipynb, or stdin"] --> Gate["Import-gated PackSet"]
    Gate --> Sem["Build semantic model"]
    Sem --> Check["Single-pass AST rule walk"]
    Check -->|"default"| Out["pretty, concise, json, sarif, github"]
    Check -->|"--since or --baseline"| DiffGate["Git or baseline filter"]
    DiffGate --> Out
    Check -->|"--fix on disk"| FixDisk["Validated in-place autofix"]
    FixDisk --> Out
    Check -->|"--diff"| DiffOut["Unified diff on stdout"]
    Check -->|"stdin --fix"| StdinOut["Fixed source on stdout"]
    Out --> Exit["Exit 0, 1, or 2"]
    DiffOut --> Exit
    StdinOut --> Exit
```

## Installation

Install prebuilt wheels with `uv` or `pip`.

```bash
uv tool install xpx
# or
pip install xpx
```

`xpx` uses syntax and name resolution without a type checker. CI caps the stripped Linux binary at 12 MiB.

### Type-aware checks

Starting with 0.4.0, use `xpx-typed` to run the same checks plus rules that need Astral's `ty`. For example, `polars/polars-collect-in-loop` checks that the receiver is a `LazyFrame` before reporting a repeated query.

```bash
uv tool install xpx-typed
xpx-typed check --select polars/polars-collect-in-loop path/to/project
```

To install both commands in a virtual environment, run `pip install "xpx[typed]"` or `uv pip install "xpx[typed]"`. The extra pins `xpx-typed` to the same version as `xpx`. The two commands stay independent: `xpx` always runs the pure analyzer, and uninstalling either package leaves the other command in place.

`uv tool install "xpx[typed]"` exposes only `xpx` because uv puts only the requested package's executables on your PATH by default. To expose both commands, run:

```bash
uv tool install --with-executables-from xpx-typed "xpx[typed]"
```

`xpx-typed` ships as wheels for Linux (glibc and musl) and macOS on x86-64 and ARM64, and Windows on x86-64. To build it from a checkout with Rust 1.101, run `cargo install --locked --path . --features typed --bin xpx-typed`.

Typed rules assume library APIs behave as declared. If your code replaces methods or functions at runtime, for example with `setattr(np, "diag", ...)`, review suggested fixes before applying them.

## Quick start

`xpx check` reads files, directories, or stdin (`-`), defaulting to `.`.

```bash
# Check a project
xpx check path/to/project

# Limit worker threads (defaults to RAYON_NUM_THREADS or CPU count)
xpx check -j 4 path/to/project

# Filter by pack or rule ID
xpx check --select pandas,numpy --ignore pandas/plot-kind-argument path/to/project

# Show all findings while failing CI only on warnings and errors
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

## Autofixes and diffs

`xpx check --fix` applies safe fixes in place. Add `--unsafe-fixes` (or set `unsafe-fixes = true` in config) to include fixes that can change behavior or need manual review. Pass `--no-config --fix` to apply safe fixes only regardless of project settings.

`xpx check --diff` runs the same validated autofix pipeline in memory and prints deterministic unified diffs to `stdout` without editing files.

```bash
xpx check --fix path/to/project
xpx check --fix --unsafe-fixes path/to/project
xpx check --diff path/to/project
xpx check --diff --show-fixes path/to/project
```

Running `xpx check --diff` on `df.plot(kind="bar")` prints a unified diff:

```diff
--- example.py
+++ example.py
@@ -1,3 +1,3 @@
 import pandas as pd
 df = pd.DataFrame({"a": [1, 2]})
-df.plot(kind="bar")
+df.plot.bar()
```

- `--diff` overrides `--format` and sorts file diffs by path. Combining `--diff` with `--fix` or `--statistics` exits with code `2`.
- `--diff` exits with code `1` when previewed changes or remaining findings meet `--fail-on`. Advisory diffs below `--fail-on` print and exit with code `0`.
- `--show-fixes` prints a per-rule fix count table to `stderr` (sorted by count descending, then rule ID ascending), keeping `stdout` clean for `--diff`, structured formats, and stdin `--fix`. `--show-fixes` also renders suggested patches inline in `--format pretty`.
- `xpx check - --stdin-filename <PATH> --fix` writes the fixed source (or original source on syntax errors) to `stdout` and sends remaining findings, fix summaries, and errors to `stderr`. Passing `--statistics` or an explicit structured format (`json`, `sarif`, `github`) with stdin `--fix` exits with code `2`. A structured `format` inherited from config falls back to `concise` on `stderr`.

## Inspect rules offline

`xpx` embeds offline documentation and before/after examples for every rule.

```bash
xpx rules
xpx rules --format json
xpx rules --pack pandas --severity warning --fixable
xpx rule pandas/apply-pd-series
xpx rule pandas/apply-pd-series --format json
```

- `xpx rules` filters the catalog by `--pack`, `--severity` (exact default severity), and `--fixable` (which includes unsafe fixes).
- `xpx rule <id>` prints a rule's summary, explanation, fix advice, metadata, and code examples without network access.

## Output formats and severity

`xpx check` supports `pretty` (default), `concise` (alias `compact`), `json`, `sarif`, and `github`.

```bash
xpx check --format json path/to/project
xpx check --format sarif path/to/project
xpx check --format github path/to/project
xpx check --format concise path/to/project
```

- `--min-severity <error|warning|info|hint>` sets the lowest finding severity to report and autofix (default: `hint`).
- `--fail-on <error|warning|info|hint|never>` sets the lowest post-fix severity that triggers exit code `1` (default: `--min-severity`). Setting `--fail-on` below `--min-severity` or combining `--exit-zero` with `--fail-on` exits with code `2`.
- `--format json` without `--baseline`, `--since`, or [`--target`](#library-upgrade-reports) writes a JSON array (`[]` on clean runs). Each item sets `"kind"` to `"diagnostic"`, `"syntax-error"`, `"io-error"`, or `"fix-warning"`. Fixable items carry `"fix": { "applicability", "edits" }`, where `"applicability"` is `"safe"`, `"unsafe"`, or `"display-only"`, and each edit carries byte offsets (`start`, `end`), 1-based `location` / `end_location`, and replacement `content`.
- `--format sarif` writes an OASIS SARIF 2.1.0 log (`columnKind: "unicodeCodePoints"`) with deduplicated `tool.driver.rules`, sorted `results`, RFC 3986 artifact URIs, 1-based spans, and stable `primaryLocationLineHash` fingerprints. Execution errors and fix warnings appear under `runs[0].invocations[0].toolExecutionNotifications`.
- `--format github` writes GitHub Actions workflow annotations.
- `--statistics` prints per-rule finding counts and fixable counts (including unsafe fixes) in text or JSON.

## Gate new findings in CI

Gate only newly introduced findings on an existing codebase by comparing against a Git commit or a committed baseline file.

```mermaid
flowchart LR
    Current["Current scan"] --> Compare["Match by path, rule, scope, snippet hash, severity"]
    Ref["--since GIT_REF or --baseline PATH"] --> Compare
    Compare --> New["new -> reported + gates exit code"]
    Compare --> Old["unchanged -> counted in summary"]
    Compare --> Gone["resolved -> counted in summary"]
```

```bash
# Compare the working tree with the PR merge base
xpx check --since "$(git merge-base origin/main HEAD)" --fail-on warning

# Save existing findings once, then gate against the baseline
xpx check --write-baseline xpx-baseline.json
xpx check --baseline xpx-baseline.json --prune-baseline
```

### Comparing against Git (`--since`)

`--since <GIT_REF>` invokes the installed `git` executable and compares the current working tree (staged, unstaged, and untracked files) with `<GIT_REF>`. Both sides apply the current rule settings and path filters. A missing commit or repository exits with code `2`.

- **Renames and copies:** Git rename detection tracks moves from eligible source paths and marks findings in deleted files as resolved. Stage moved files or run `git mv` so Git detects the rename. Moves paired with heavy edits that Git reports as delete + add count the destination as new; extra copies count as new files.
- **Whole-file scope:** `xpx` analyzes whole files on both sides, so changing an import can flag a call on an untouched line. Invalid historical Python or notebook content supplies no matches. Files that fail to parse today still fail the check and never resolve prior findings.
- **Symlinks:** Explicit symlink paths filter by the spelling passed on the CLI. A new link can match findings in its target if a repository walk included the target at `<GIT_REF>`. Checking only a retargeted link marks files leaving the selection as resolved and files entering it as new; pass both directories to compare across revisions.
- **Checkout filters and external paths:** Git applies checkout filters when reading historical blobs (a Git version supporting `GIT_ATTR_SOURCE` applies the commit's `.gitattributes`, and Git LFS may fetch missing objects). Tracked reference docstrings load from `<GIT_REF>`. Both sides share current `references` paths, current `surname-directory` entries, and current contents for explicitly configured ignored files or paths outside the repo. Moving a reference directory together with its config can flag existing names, and catching findings caused solely by adding a `surname-directory` entry requires a saved baseline. Check Git submodules in their own repositories.

### Comparing against a baseline (`--baseline`)

`--write-baseline <PATH>` writes visible findings to a sorted, versioned JSON file and exits with code `0` even when findings exist. Syntax or IO errors prevent the write.

- **Path normalization:** Stored paths use forward slashes relative to the Git root, falling back to the config root (if it contains all targets), the working directory (if it contains all targets), or the targets' common directory. Use the same root and rule selection when comparing against the baseline.
- **Matching:** Each finding matches once by normalized path, rule ID, enclosing class and function names, effective severity, and a hash of the finding snippet. Counting separately per effective severity stops an existing warning from hiding a new error; stored entries keep the base rule severity and apply current overrides during comparison.
- **Edit stability:** Whole-definition findings hash the declaration header so unrelated body edits preserve matches, while body-sensitive findings (such as repeated blocks and element-wise loops) hash the body. Moving a function within a file or adding a comment inside a call preserves matches. Moving a function to another file or adding a second identical finding in the same function counts as new. Notebook code cells share one module.
- **Pruning:** `--prune-baseline` requires `--baseline` and warns about unmatched entries in the checked scope without editing the file. Review new findings first, then rerun `--write-baseline` on the full project to refresh the snapshot. Rerunning `--write-baseline` replaces the whole file and accepts all current findings.
- **Mode rules and output:** Run `--since`, `--baseline`, or `--write-baseline` one at a time on disk files without `--fix` or `--diff`. Standard severity and exit flags apply, and syntax or IO errors always surface. Text output prints `new`, `unchanged`, and `resolved` counts. JSON output returns `{"summary":{"new":1,"unchanged":2,"resolved":0},"diagnostics":[...]}` (or `"statistics"` with `--statistics`), placing stale baseline warnings in `summary.warning`. SARIF records counts under `runs[0].properties`; GitHub Actions emits a notice and any warning.

External SARIF tools such as `reviewdog` handle PR annotations and SARIF Multitool handles log processing. Run `xpx check --since` first when you need whole-file Git comparison with rename tracking and function-scoped duplicate counts, or `xpx check --baseline` for non-Git environments.

## Jupyter notebooks

`xpx check` analyzes nbformat 4 `.ipynb` files passed directly, discovered in directories, or piped through stdin with `--stdin-filename <NAME>.ipynb`.

- **Shared module scope:** All Python code cells parse into one module, so `import pandas as pd` in cell 1 resolves in cell 8. IPython magics and shell escapes parse cleanly. `xpx` skips non-Python cells and non-Python cell magics (such as `%%bash` or `%%memit`). `xpx` also skips a notebook when metadata names another language, or when `kernelspec` omits `language` and `language_info` is absent.
- **Read-only checks:** `--fix` and `--diff` never edit notebooks. Each notebook emits an `io-error` and causes exit code `2`, while `.py` files in the same run still process normally. Add `extend-exclude = ["*.ipynb"]` to run `--fix` or `--diff` across directories holding notebooks (exclude patterns are case-sensitive, so `.IPYNB` needs its own pattern). Notebook findings omit suggested fixes.
- **Excluded module rules:** `python/import-side-effect` and `python/vague-module-name` skip notebooks because notebooks are unimported scripts.

Notebook locations use `cell N:line:column`. `N` counts all cells from 1 (including Markdown cells), and line numbers restart at 1 in each cell.

| Format | Notebook location |
|---|---|
| `pretty`, `concise` | `notebook.ipynb:cell 4:3:9` |
| `json` | `cell` (and `cell_id` when present), with `line`, `column`, `start`, and `end` relative to the cell |
| `sarif` | `logicalLocations` names the cell and `locations[].properties` stores exact coordinates; `region` points to the start of the JSON file |
| `github` | Included in the annotation message text |

## Configuration

`xpx check` resolves tool settings once per run by walking upward from the common ancestor of all target paths (or `.`). `xpx.toml` takes precedence over `pyproject.toml` in each directory. `xpx check` skips any `pyproject.toml` lacking `[tool.xpx]` so discovery keeps walking upward.

`xpx check` resolves `[project].dependencies` version floors per file from each file's nearest Python project boundary (`pyproject.toml` with `[project]`, `[tool.poetry]`, or `[build-system]`, stopping at malformed `pyproject.toml`, `setup.cfg`, or `setup.py`). Nested subpackages keep their own floors without inheriting higher minimums from a parent workspace.

```text
monorepo/
├── xpx.toml                 # Tool settings for the whole run (wins over sibling pyproject.toml)
├── pyproject.toml           # Provides [project].dependencies for files outside legacy_pkg/
└── packages/
    └── legacy_pkg/
        ├── pyproject.toml   # Nearest project boundary; its floor applies inside legacy_pkg/
        └── model.py
```

- Pass `--config <PATH>` to load a specific `xpx.toml` or a `pyproject.toml` containing `[tool.xpx]` (recommended for monorepos and pre-commit hooks). Pass `--no-config` to ignore both tool config and `[project].dependencies`.
- CLI flags override matching config keys independently (`--select` overrides `select` while keeping configured `ignore`; pass `--no-config --select ...` to clear project ignores). A stricter CLI `--min-severity` clamps an inherited `fail-on` upward when `--fail-on` is omitted.
- Unknown keys, invalid selectors, invalid glob patterns (including leading `/` or `!`), invalid `python-version` values, and invalid `[tool.xpx.library-versions]` specifiers exit with code `2`.

Example `pyproject.toml` (in `xpx.toml`, drop the `tool.xpx.` prefix and place keys at the top level):

```toml
[project]
requires-python = ">=3.11"
# Unconditional PEP 508 lower bounds (>=, ==, ~=, >) unlock version-gated Safe autofixes.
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
# Target minimum Python version (also evaluates `python_version` dependency markers).
python-version = "3.12"
python = ".venv/bin/python"

[tool.xpx.library-versions]
# Per-package overrides take precedence over `[project].dependencies`.
# Accepts PEP 440 specifier lists (`">=6.4"`, `">=2.0, <3.0"`, `"<3.0"`) or bare floors (`"6.4"`).
pymc = ">=6.4"

[tool.xpx.per-file-ignores]
"tests/**" = ["python/hasattr-probe"]
"__init__.py" = ["python/import-alias"]

[tool.xpx.rules]
"python" = "info"
"pandas/apply-pd-series" = "error"

[tool.xpx.references]
# Empty list disables `python/citation-outside-references`.
citation-paths = ["src"]
# Project-wide source-word collection for `python/source-derived-name` (disabled until configured).
name-paths = ["src", "tests"]
surname-reference-paths = ["src"]
title-acronym-paths = ["src"]
banned-words = ["webel", "mstl"]
surname-directory = "papers"
allowed-names = ["distortion"]
```

### Import contracts

Use `xpx-typed check` to enforce package boundaries. In `pyproject.toml`:

```toml
[tool.xpx.architecture]
layers = ["shop.web", "shop.services", "shop.domain"]

[[tool.xpx.architecture.forbidden]]
from = ["shop.domain", "shop.services"]
to = ["shop.database"]
```

In `xpx.toml`, omit `tool.xpx.` from both headings. You can use either contract alone.

- **`policy/layers`** lists layers from highest to lowest. A layer may import its own modules or lower layers. For example, `shop.web` may import `shop.domain`, but `shop.domain` cannot reach `shop.web` even through an unlisted module.
- **`policy/forbidden`** bans every direct or indirect import from a module in `from` to one in `to`. Repeat the table for another ban.
- Each dotted name covers the module and its submodules. Use at least two layers and nonempty lists. Names in a list cannot overlap.

Both contracts follow explicit workspace imports, including relative imports, imports inside functions and imports guarded by `if TYPE_CHECKING:`. The typed build checks configured module names against the project root and its `src/` directory before scanning. They skip dynamic imports and external libraries. For each forbidden destination, the warning points to the first import and shows one shortest chain, e.g. `shop.domain -> shop.helpers -> shop.database`. Source order breaks ties. Use `--fail-on policy/layers` to gate only layer violations or `# xpx: ignore[policy/forbidden]` on the reported import to suppress a ban.

Pure `xpx` and `--type-check off` warn and skip import contracts. Other checks still run, so editors and pre-commit can share the CI configuration.

The typed rule `untangle/dotted-symbol-alias` also uses workspace resolution. It flags public aliases such as `parse = parser.parse` and points to the binding in `parser`. It needs no architecture configuration.

### Minimum library versions

Some autofixes adopt APIs missing from older library releases, such as replacing `np.trapz` with `np.trapezoid` (NumPy 2.0). A version-gated fix stays `unsafe` unless the declared minimum supports the replacement and all other safety checks pass.

`xpx` reads `[project].dependencies` from each file's nearest Python project boundary. `xpx` never infers minimums from installed packages or non-PEP-621 files (such as lockfiles or `requirements.txt`).

Declare overrides or non-PEP-621 floors under `[tool.xpx.library-versions]` in `pyproject.toml`, or under `[library-versions]` in `xpx.toml`:

```toml
[library-versions]
numpy = ">=2.0"
```

- Satisfiable lower bounds come from `>=`, `==`, `~=`, or `>`. Wildcards like `==3.0.*` allow prereleases and cannot establish a `3.0` floor. Dependencies with unproven environment markers are ignored.
- Package names follow PEP 503 normalization and accept common aliases (e.g., `sklearn` for `scikit-learn`, `sklego` for `scikit-lego`).

### Library upgrade reports

Use `--target` once per library distribution to preview a new minimum version. Each target takes a single PEP 440 version. Pre-releases sort before the final release, so `3.0rc1` falls below a `3.0` minimum. Unknown packages, non-library packs, and duplicate targets, including aliases for the same package, exit with code 2. Use `--python-version` for Python itself. The report uses the declared minimum for each file as its starting point and leaves files and dependencies untouched.

```bash
xpx check --target pandas=3.0 --target numpy=2.0 src/
xpx check --target arch=6.2 --format json model.py
```

The report groups findings by canonical distribution name and target version. It covers rules with explicit version metadata. A variant applies from `since` up to, but excluding, `until`.

- **Will break / deprecated at target** lists active errors, deprecations, and behavior changes.
- **Newly redundant / cleanup opportunities** includes active hints, informational findings, modernization suggestions, and redundant defaults such as `forecast(reindex=False)` in arch 6.2.
- **Newly unlockable safe fixes** lists edits that pass all other safety checks and whose replacement requires a higher minimum than the project declares, or has no declared minimum. A fix can appear here alongside its diagnostic. For example, PyMC 6.0 deprecates `nuts_sampler_kwargs=`, but the safe rewrite requires 6.4.

The terminal marks a finding `already flagged at the declared minimum` when the rule also applies at the project's current minimum. A deprecated API can still stop working at the target. For example, scikit-learn deprecated `OneHotEncoder(sparse=False)` in 1.2 and removed `sparse` in 1.4. The terminal also shows any unmet replacement requirement.

Both formats list findings without version metadata separately, with the rule ID and source location. The JSON report puts them in the `unversioned_findings` array. They do not count toward the exit status. The report flags packages with no version-bounded rules. An empty report for such a package gives no assurance of compatibility.

JSON returns a `targets` array with `library`, `target_version`, `has_versioned_rules`, `unversioned_findings`, `breaking`, `cleanup`, and `unlocked_fixes` per group, plus a separate `errors` array. Findings include `active_at_declared_floor` (`null` when unknown), the interval, and, when applicable, `replacement_package` and `replacement_minimum`. The replacement can come from another distribution. For example, migrating a MAPIE import to `numpy.typing.NDArray` requires NumPy 1.21.

The usual rule selectors, suppressions, severity filters, and exit policy apply. Severity overrides affect filtering and exit status while each finding keeps its original upgrade category. A newly safe fix alone adds nothing to the issue count or exit status. Use pretty, concise, or JSON output. Fix, diff, statistics, regression modes, and `--fail-on policy/<id>` cannot be combined with `--target`.

### File selection, severity, and references

- `per-file-ignores` matches project-relative globs. Anchor a single-segment filename at the project root with `./name.py`; bare filenames without `/` match at any depth.
- `[tool.xpx.rules]` overrides severities with `<pack>/<rule>` > `<rule>` > `<pack>` precedence for filtering, exit gating, autofixes, and comparisons.
- `exclude` replaces default directory exclusions (`build`, `dist`, `venv`, `.venv`, `__pycache__`, `node_modules`, `site-packages`, `.tox`, `.nox`, `.mypy_cache`, `.pytest_cache`, `.ruff_cache`, `_build`, `buck-out`, `.eggs`, `.git`, `.hg`, `.svn`, and similar caches); `extend-exclude` appends to them during directory walks. Hidden directories and `.gitignore` rules filter separately; explicitly passed files and target directories always run.
- `python/citation-outside-references` stays off until `[tool.xpx.references].citation-paths` lists project-relative files or directories.
- `python/source-derived-name` stays off until at least one source word comes from `banned-words`, immediate `<surname><4-digit-year>...` subdirectories of `surname-directory`, quoted title acronyms in numpydoc `References` sections under `title-acronym-paths`, or NFKD ASCII-folded first-author surnames under `surname-reference-paths`. Reference sources load project-wide from the config root even when checking one file. Omitting `name-paths` checks the whole project; case-insensitive `allowed-names` exempts exact identifiers, `Literal[...]` strings, and derived source words.

## Inline suppressions

Silence a single finding inline with `# xpx: ignore[<pack>/<rule>]`. The dedicated prefix avoids Ruff `# noqa` / `RUF105` collisions and coexists with `# type: ignore[...]` and `# noqa: ...`.

```python
import pandas as pd

df["pair"].apply(pd.Series)  # xpx: ignore[pandas/apply-pd-series] -- legacy caller
import typing as typing  # noqa: PLC0414  # xpx: ignore[python/import-alias]
```

- Separate multiple rule IDs with commas inside `[...]`. Full `<pack>/<rule>` IDs are recommended; unambiguous bare rule names also work. Ambiguous bare names, pack names, `xpx/*` suppression rules, unknown rule IDs, and malformed `# xpx:` directives emit `xpx/invalid-suppression` (warning).
- Unused or duplicate suppressions for active, enabled rules emit `xpx/unused-suppression` (warning). Suppressions for rules disabled via `--select`, `--ignore`, `per-file-ignores`, or inactive reference config remain quiet.
- Suppressions match on a finding's start or end line (including backslash continuations and closing lines of enclosing multiline strings) and prevent both reporting and `--fix` rewrites.
- Configure `xpx/unused-suppression` and `xpx/invalid-suppression` with `ignore`, `per-file-ignores`, or `[tool.xpx.rules]`.

## Exit codes

| Code | Meaning |
|---:|---|
| `0` | Clean run: no syntax errors, no IO errors, and no remaining findings (or previewed `--diff` fixes) at or above `--fail-on`. Successful `--write-baseline` runs also exit `0` even when recorded findings meet `--fail-on`. |
| `1` | Python syntax errors, remaining findings meeting `--fail-on`, or previewed `--diff` fixes meeting `--fail-on` |
| `2` | CLI usage, configuration, Git, or IO error (including malformed notebooks, or `--fix`/`--diff` on a notebook) |

## Rule packs

`xpx rules --format json` lists 610 entries: 608 domain rules plus 2 inline suppression checks. The `optimize`, `python` and `xpx` packs run without imports. Of the 45 declared packs, `feature-engineering` and `time-series` remain empty stubs.

| Pack | Rules | Pack | Rules | Pack | Rules |
|---|---:|---|---:|---|---:|
| `arch` | 13 | `mlforecast` | 4 | `shap` | 10 |
| `category_encoders` | 16 | `model_diagnostics` | 5 | `skfolio` | 7 |
| `coreforecast` | 3 | `numpy` | 63 | `sklearn` | 46 |
| `cvxpy` | 8 | `optbinning` | 6 | `sklego` | 24 |
| `dspy` | 11 | `optimize` | 1 | `skore` | 5 |
| `effector` | 8 | `optuna` | 5 | `skrub` | 6 |
| `feature_engine` | 6 | `optuna_integration` | 7 | `statsforecast` | 1 |
| `fippy` | 7 | `pandas` | 127 | `statsmodels` | 6 |
| `glum` | 6 | `plotly` | 11 | `tslearn` | 8 |
| `hamilton` | 1 | `polars` | 6 | `utilsforecast` | 2 |
| `hierarchicalforecast` | 1 | `pymc` | 7 | `venn_abers` | 5 |
| `interpret` | 5 | `pymoo` | 23 | `xgboost` | 6 |
| `lightgbm` | 5 | `python` | 44 | `xpx` | 2 |
| `linearmodels` | 24 | `quantile_forest` | 4 |  |  |
| `mapie` | 14 | `scipy` | 41 |  |  |

## Pre-commit

Use the wheel-only mirror ([`bjoernaagaard/xpx-pre-commit`](https://github.com/bjoernaagaard/xpx-pre-commit)) to run `xpx-check` (or its `xpx` alias) from prebuilt PyPI wheels without installing Rust.

```yaml
repos:
  - repo: https://github.com/bjoernaagaard/xpx-pre-commit
    rev: v0.3.1
    hooks:
      - id: xpx-check
```

Pointing pre-commit directly at `https://github.com/bjoernaagaard/xpx` builds from source via `maturin` and requires a Rust toolchain. Pre-commit hooks filter by `types_or: [python, pyi]`, so `.ipynb` notebooks run only via `xpx check` directly.

## Development

```bash
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
cargo bench --bench analyzer -- --quick
uv build --wheel
```
