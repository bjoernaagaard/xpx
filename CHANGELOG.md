# Changelog

Notable changes to `xpx` appear here. Versioning follows [Semantic Versioning](https://semver.org/).

## [0.1.0] - 2026-12-28

### Added

- Standalone Rust binary (`xpx`) built on Astral's `0.0.25` Python parser and semantic crates, packaged as a Python wheel via `maturin`.
- CLI commands `xpx check` (`--fix`, `--unsafe-fixes`, `--select`, `--ignore`, `--format pretty|compact|json`) and `xpx rules`.
- 557 registered rules across 35 active packs:
  - `pandas` (125), `numpy` (63), `sklearn` (43), `python` (42), `scipy` (41), `linearmodels` (24), `pymoo` (23), `sklego` (23), `category_encoders` (16), `mapie` (14), `arch` (13), `dspy` (11), `plotly` (11), `shap` (10), `effector` (8), `tslearn` (8), `fippy` (7), `optuna_integration` (7), `pymc` (7), `feature_engine` (6), `glum` (6), `optbinning` (6), `skrub` (6), `interpret` (5), `model_diagnostics` (5), `skore` (5), `venn_abers` (5), `optuna` (4), `quantile_forest` (4), `cvxpy` (3), `polars` (2), `hamilton` (1), `lightgbm` (1), `skfolio` (1), `xgboost` (1).
- Import-gated pack execution via a `PackSet` bitmask so library packs skip files without matching imports (`python` runs on every file).
- Single-pass AST visitor with semantic binding resolution, unambiguous module checks, assignment-origin checks, loop-context tracking, and conflict-free autofixes with `Safe` and `Unsafe` applicability.
- Pre-commit hook definitions (`xpx-check`, `xpx`), Criterion benchmarks, and GitHub Actions CI plus cross-platform release workflows.

### Known Limitations

- `feature-engineering` (3 rules) and `time-series` (5 rules) workflow packs remain empty stubs pending a decision on import gating.
- `python/source-derived-name` requires project-level `[tool.xpd.references]` configuration and remains unregistered in `0.1.0`.
