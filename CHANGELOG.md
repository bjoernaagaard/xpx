# Changelog

Notable changes to `xpx` appear here. Versioning follows [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- OASIS SARIF 2.1.0 output (`xpx check --format sarif`, also configurable via `format = "sarif"`) with deduplicated `tool.driver.rules`, RFC 3986 normalized artifact URIs, 1-based Unicode code-point spans, deterministic `primaryLocationLineHash` fingerprints, and `toolExecutionNotifications` for syntax, IO, and autofix errors (#21).
- In-memory stdin autofixing (`xpx check - --stdin-filename <PATH> --fix`, compatible with `--unsafe-fixes` and `--show-fixes`) writing fixed Python source cleanly to `stdout` while routing remaining diagnostics and errors to `stderr` without touching disk (#21).
- Read-only fix previews (`xpx check --diff`, compatible with `--unsafe-fixes` and `--stdin-filename`) rendered as deterministic unified diffs via `similar`, reusing the exact converged in-memory fix pipeline without writing to disk (#20).
- `--show-fixes` flag displaying deterministic per-rule applied/previewed fix summaries on `stderr` (preserving machine-readable `stdout`) and native suggested fix patches in `--format pretty` output (#20).
- Additive structured `"fix"` metadata (`applicability` and `edits` with byte offsets, 1-based line/column spans, and replacement content) on fixable diagnostic items in `--format json` output (#20).
- Declared minimum library version floor detection from `pyproject.toml` `[project].dependencies` (parsed via `pep508_rs` / `pep440_rs`, scoped per file to the nearest project boundary, honoring upper bounds, and conservatively ignoring unproven environment markers) and explicit `[tool.xpx.library-versions]` / `[library-versions]` overrides to safely promote eligible version-gated autofixes across 20 rules (`arch`, `category_encoders`, `linearmodels`, `mapie`, `numpy`, `pandas`, `pymc`, `pymoo`, `scipy`, `sklearn`, `sklego`) without ever reading lockfiles or installed environments (#7).
- Project configuration discovery (`xpx.toml` taking precedence over `pyproject.toml` `[tool.xpx]`) with strict unknown-key rejection, `--config <PATH>`, and `--no-config` CLI flags (#6).
- Support for `select`, `ignore`, `per-file-ignores`, `[tool.xpx.rules]` per-rule/pack severity overrides, `fail-on`, `min-severity`, `unsafe-fixes`, `format`, `exclude`, `extend-exclude`, `python-version`, `python`, and `[tool.xpx.references]` (#6).
- Ruff-safe inline suppressions (`# xpx: ignore[<pack>/<rule>] -- <reason>`) parsed from lexer comment tokens, with `xpx/unused-suppression` and `xpx/invalid-suppression` diagnostics and `--fix` awareness (#6).
- Project-wide `[tool.xpx.references]` collection (`banned-words`, `surname-directory`, `title-acronym-paths`, `surname-reference-paths`, `allowed-names`, `name-paths`) and the `python/source-derived-name` rule, completing 558/558 non-workflow pure rules (#6).

### Changed

- Version-gated `sklearn/removed-in-sklearn` edits for `loss="log_loss"` (`scikit-learn >= 1.1`), `criterion="squared_error"`/`"absolute_error"` and `loss="squared_error"` (`scikit-learn >= 1.0`), and `AdaBoostClassifier(algorithm="SAMME")` removal (`scikit-learn >= 1.6`) so they stay conservatively `Unsafe` until a declared `scikit-learn` floor satisfies them (#7).
- Gated `python/citation-outside-references` behind `[tool.xpx.references].citation-paths` so the rule stays disabled by default when unconfigured (#6).
- Applied standard default directory exclusions (`build`, `dist`, `venv`, `__pycache__`, `node_modules`, `site-packages`, etc.) during directory traversal when `exclude` is not explicitly overridden (#6).

## [0.1.1] - 2026-12-28

### Added

- `--min-severity <error|warning|info|hint>`, `--fail-on <error|warning|info|hint|never>`, and `--exit-zero` flags on `xpx check` to separate diagnostic visibility and autofix eligibility from CI exit gating (#32).
- Backward-compatible `--format compact` CLI alias for `--format concise` (#3).
- Structured `"kind": "fix-warning"` items in `--format json` output for skipped autofixes (keeping `[]` on clean runs) (#3).
- Release workflow validation gate calling `ci.yml` (`fmt`, `clippy`, `nextest`, `doc`) before GitHub Release / PyPI publication and smoke tests across all 7 wheel targets (#10, #36).

### Fixed

- Restricted `python/multi-line-call-argument` to direct unparenthesized positional call arguments, eliminating false positives on keyword arguments, unpacked arguments, and parenthesized calls (#30).
- Rejected explicitly supplied `.ipynb` files (and symlinks to `.ipynb`) with an `io-error` and exit code `2` instead of parsing notebook JSON as Python (#28).
- Downgraded version-gated `Safe` autofixes that can raise or change behavior on older library releases to `Unsafe` (`arch/reindex-is-default`, `arch/removed-in-arch` `plot_type=`, `category_encoders/deprecated-in-category-encoders` `max_sample=`, `mapie/removed-in-mapie` `mapie._typing`, `numpy/removed-in-numpy-2` `np.exceptions.*`/`np.trapezoid`/`np.lib.array_utils.byte_bounds`/`method=`, and `sklego/removed-in-sklego` `as_frame=`) (#4).
- Exempted `.pyi` stub files from same-name re-export removal (`from lib import X as X` and `import X as X`) in `python/import-alias` (#4).
- Hardened `apply_fixes` to preserve intra-fix same-offset insertion order, restrict cross-fix zero-width deduplication to AST-verified import insertions, avoid double-counting duplicate fixes, and isolate invalid autofixes per fix in `check_file` (#5).

## [0.1.0] - 2026-12-28

### Added

- Standalone Rust binary (`xpx`) built on Astral's `0.0.25` Python parser and semantic crates, packaged as a Python wheel via `maturin`.
- CLI commands `xpx check` (`--fix`, `--unsafe-fixes`, `--select`, `--ignore`, `--format pretty|concise|json`) and `xpx rules`.
- 557 registered rules across 35 active packs:
  - `pandas` (125), `numpy` (63), `sklearn` (43), `python` (42), `scipy` (41), `linearmodels` (24), `pymoo` (23), `sklego` (23), `category_encoders` (16), `mapie` (14), `arch` (13), `dspy` (11), `plotly` (11), `shap` (10), `effector` (8), `tslearn` (8), `fippy` (7), `optuna_integration` (7), `pymc` (7), `feature_engine` (6), `glum` (6), `optbinning` (6), `skrub` (6), `interpret` (5), `model_diagnostics` (5), `skore` (5), `venn_abers` (5), `optuna` (4), `quantile_forest` (4), `cvxpy` (3), `polars` (2), `hamilton` (1), `lightgbm` (1), `skfolio` (1), `xgboost` (1).
- Import-gated pack execution via a `PackSet` bitmask so library packs skip files without matching imports (`python` runs on every file).
- Single-pass AST visitor with semantic binding resolution, unambiguous module checks, assignment-origin checks, loop-context tracking, and conflict-free autofixes with `Safe` and `Unsafe` applicability.
- Pre-commit hook definitions (`xpx-check`, `xpx`), Criterion benchmarks, and GitHub Actions CI plus cross-platform release workflows.

### Known Limitations

- `feature-engineering` (3 rules) and `time-series` (5 rules) workflow packs remain empty stubs pending a decision on import gating.
- `python/source-derived-name` requires project-level `[tool.xpd.references]` configuration and remains unregistered in `0.1.0`.
