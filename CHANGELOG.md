# Changelog

Notable changes to `xpx` appear here. Versioning follows [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.9.0] - 2027-01-02

### Added

- 33 new rules across 6 new library packs (`dagster`, `fastapi`, `httpx`, `pyarrow`, `pydantic`, `pytest`) and `python`, bringing the catalog to **674 domain rules across 54 active packs** plus 2 inline suppression checks (676 total, after retiring 4 rules) (#120, #138, #140):
  - `dagster` (new pack): `dagster/asset-context-isinstance-op-context`, `dagster/deprecated-asset-selection-method`, `dagster/deprecated-compute-kind`, `dagster/env-var-in-configurable-resource`, `dagster/superseded-freshness-api`.
  - `fastapi` (new pack): `fastapi/json-response-jsonable-encoder`, `fastapi/lifespan-overrides-event-handlers`.
  - `httpx` (new pack): `httpx/client-in-loop`, `httpx/deprecated-verify-str`, `httpx/ignored-transport-options`, `httpx/incomplete-timeout-config`, `httpx/invalid-mount-key`.
  - `pyarrow` (new pack): `pyarrow/concat-in-loop`, `pyarrow/parquet-null-comparison-filter`, `pyarrow/read-parquet-all-columns`.
  - `pydantic` (new pack): `pydantic/after-validator-classmethod`, `pydantic/default-factory-later-field`.
  - `pytest` (new pack): `pytest/wide-scope-instance-fixture` (plus 3 test rules moved from `python`, below).
  - `python`: `python/annotations-name-in-body`, `python/comparison-dunder-truth-test`, `python/context-decorator-on-deferred-function`, `python/counter-fromkeys`, `python/elementtree-truth-value`, `python/exception-only-last-line`, `python/gzip-fileobj-without-mode`, `python/instance-annotations-access`, `python/json-unknown-keyword`, `python/memory-stream-truncate-without-seek`, `python/parenthesized-string-membership`, `python/regex-flag-as-position`, `python/strptime-day-without-year`, `python/strptime-format-flag`, `python/userdict-popitem-bypasses-override`.
- Target Python version configuration via `target-version` in `[tool.xpx]` (falling back to `[tool.ruff] target-version`, `[project] requires-python` lower bound, and `PythonVersion::latest()`), wired into `SemanticModel` and version-aware rules (#136).
- Enforced `cargo-deny` dependency bans (`deny.toml`) and an unconditional 12 MiB stripped release binary size gate in CI (#99).

### Changed

- **Breaking:** moved four third-party rules out of the always-active `python` pack into import-gated library packs. Update full IDs in `select`, `ignore`, `per-file-ignores`, and inline suppressions; short names are unchanged. Selecting or ignoring `python` no longer covers these rules (#139):
  - `python/test-rerun` is now `pytest/test-rerun`.
  - `python/test-skip` is now `pytest/test-skip`.
  - `python/test-suppressed-health-check` is now `pytest/test-suppressed-health-check`.
  - `python/optional-numpy-scalar` is now `numpy/optional-numpy-scalar`.
- The `pytest` pack now activates on `pytest`, `unittest`, `flaky`, or `hypothesis` imports; `pytest/test-skip` and `numpy/optional-numpy-scalar` no longer match names that the file never imports, and `numpy/optional-numpy-scalar` preserves original expression source text in autofixes (#139).
- Extended `python/sqlite-connect-keyword-arguments` to cover `sqlite3.Connection` and `sqlite3.dbapi2.{connect,Connection}` (#137).
- Dropped risky unsafe autofixes across six `python` rules (`python/hasattr-probe`, `python/deprecated-without-decorator`, `python/toml-without-tomllib`, `python/strptime-without-fromisoformat`, `python/counting-loop-without-counter`, `python/setdefault-without-defaultdict`) and scoped `python/setdefault-without-defaultdict` loop phrasing to loops (#137).

### Removed

- **Breaking:** retired 4 low-signal or unsafe rules (#136, #137, #139):
  - `python/fraction-to-float` (#136).
  - `python/record-without-namedtuple` (#136).
  - `multiprocessing/unused-pool` (#137).
  - `python/orjson-loads-decoded` (#139).

### Fixed

- Tightened existing `python` and `pytest` rules and autofixes to eliminate false positives (#136, #137):
  - `python/import-alias`: removed the redundant `X as X` branch (owned by Ruff `PLC0414`), preserving explicit re-exports under `mypy --strict` (#119, #137).
  - `python/comprehension-merges-dicts`: stopped flagging `[factory(**row) for row in rows]` keyword forwarding as dict merging (#136).
  - `python/comprehension-multi-line` & `python/unpacked-comprehension`: withheld `out[k] = v` dict-expansion autofixes when both key and value are non-atomic expressions (#136).
  - `python/comprehension-two-fors`: restricted PEP 798 `[*xs for xs in lists]` advice to simple unfiltered list flattening and adapted wording to `target-version` (#136).
  - `python/hasattr-probe`: removed the noisy probe branch (#137).
  - `python/deprecated-without-decorator`: checked only positional slot 1 / `category=` for proven builtin `DeprecationWarning`/`PendingDeprecationWarning` and skipped early-return, `__getattr__`, `stacklevel >= 3`, and non-literal messages (#137).
  - `python/fallback-on-exception`: recognized standard logging (`_logger`, `self.logger`, `LOGGER`, `getLogger(...)`), `warnings.warn`, `traceback.*`, and `sys.exc_info`/`sys.exception` (#137).
  - `python/json-without-type`: stopped flagging concrete typed returns (`-> float`, `-> list[Quote]`, imported `TypedDict`) (#137).
  - `python/list-wrapped-dict-view`: silenced proven `sqlite3.Row` receivers (#137).
  - `python/strptime-without-fromisoformat`: skipped bare expression-statement validators and removed the unbound-`datetime` fallback (#137).
  - `python/counting-loop-without-counter`: excluded `async for` and non-adjacent dicts (#137).
  - `pytest/test-skip` (formerly `python/test-skip`): skipped conditional non-decorator markers and `conftest.py` (#137).

## [0.8.0] - 2027-01-01

### Added

- Ruff-parity autofix hints in `xpx check`:
  - Per-diagnostic `[*]` markers in `pretty` and `concise` output for findings eligible under the active fix mode (suppressed during `--fix` runs).
  - Footer fix hints on `stderr` (`[*] N fixable with \`--fix\``, `M unsafe fix(es) available with \`--fix --unsafe-fixes\``, or both), omitted for `--format json`.
  - Tri-state `unsafe-fixes` handling matching Ruff (`unset` advertises unsafe fixes, `false` suppresses unsafe hints, `true` or CLI `--unsafe-fixes` promotes unsafe fixes to `[*]`).

### Changed

- Allowed `xpx check --unsafe-fixes` without `--fix` to preview unsafe fixes as `[*]` without mutating files.
- Switched text `--statistics` output to Ruff-style `[*]` / `[-]` / `[ ]` eligibility markers (omitted when none are eligible or under `--fix`), keeping `--statistics --format json` unchanged.

## [0.7.0] - 2026-12-31

### Added

- 16 new rules across 6 new library packs (`aiohttp`, `asyncio`, `dask`, `joblib`, `multiprocessing`, `numba`) plus `python` and `scipy`, bringing the catalog to **645 domain rules across 48 active packs** plus 2 inline suppression checks (647 total):
  - `python`: `python/any-eq-to-in`, `python/int-math-sqrt`, `python/list-slice-on-iterator`, `python/list-wrapped-dict-view`.
  - `scipy`: `scipy/sparse-matrix-star-matmul`.
  - `asyncio` (new pack): `asyncio/run-in-async`, `asyncio/unawaited-gather`.
  - `aiohttp` (new pack): `aiohttp/unclosed-client-session`, `aiohttp/client-session-in-loop`.
  - `dask` (new pack): `dask/apply-axis-0-unsupported`.
  - `joblib` (new pack): `joblib/undelayed-parallel-call`.
  - `numba` (new pack): `numba/prange-without-parallel`.
  - `multiprocessing` (new pack): `multiprocessing/unmanaged-pool`, `multiprocessing/unused-pool`, `multiprocessing/pool-without-main-guard`, `multiprocessing/join-before-queue-get`.

### Changed

- Extended `python/elapsed-without-perf-counter` to detect saved two-endpoint wall-clock timings (`t1 = time.time(); ...; t2 = time.time(); t2 - t1`).
- Extended `pandas/row-loop` to detect `range(df.shape[0])` loops with eager row loads while skipping deferred annotations and generator bodies.
- Extended `sklearn/vectorizer-fit-then-transform` to cover `DictVectorizer` with conservative mutation/alias guards.
- Added shared `Checker` caches (`single_root_import_cache`, `class_binding_end_cache`) and shared `rules` helpers (`unique_eager_binding`, `is_pure_literal`) to keep repeated imports and class-scope checks O(1) amortized.

## [0.6.0] - 2026-12-31

### Added

- 8 new rules across `optimize`, `python`, `numpy`, and `scipy`, bringing the catalog to **629 domain rules across 42 active packs** plus 2 inline suppression checks (631 total, after retiring 2 noisy rules) (#105):
  - `optimize`: `optimize/repeated-list-element` (with safe autofix), `optimize/list-then-sort`.
  - `python`: `python/exp-minus-one`, `python/catch-warnings-action`.
  - `numpy`: `numpy/triangular-ones`, `numpy/linalg-matrix-diagonal-trace`.
  - `scipy`: `scipy/single-use-frozen`, `scipy/redundant-sparse-array-wrapper`.

### Changed

- Consolidated shared native helpers across packs (`edits::has_class_scope_name_collision`, `rules::is_unshadowed_builtin`, `rules::is_deprecated_decorator`, `numpy::numpy_member`) and handled materialized `BindingKind::Builtin` bindings for `from builtins import ...` in `Checker::scope_bindings_tail_for_any_module` (#105).

### Removed

- Retired `pandas/inline-column-list` and `python/wildcard-import` due to low signal / high noise (#105).

### Fixed

- Tightened 10 existing rules and autofixes across `optimize`, `pandas`, `python`, and `scipy` (#104, #105):
  - `optimize`: exclude local tuple lookups from `optimize/repeated-mask`.
  - `pandas`: skip pyarrow engine advice on known text `open()` / `io.StringIO` streams in `pandas/read-json-lines-engine`, and fix `pandas/mask-precedence` false positives.
  - `python`: preserve Pydantic dataclass validation (bare and called `@pydantic.dataclasses.dataclass`) in `python/record-without-namedtuple`, resolve Hypothesis `HealthCheck` semantically in `python/test-suppressed-health-check`, resolve pytest/unittest skip markers before unsafe edits in `python/test-skip`, fix `python/symbol-alias` and `python/import-alias` false positives, and clarify `python/hasattr-probe`.
  - `scipy`: remove unsafe autofix on stream warnings in `scipy/rng-keyword`.

## [0.5.0] - 2026-12-30

### Added

- 16 new rules across `polars`, `python`, `sklearn`, `numpy`, and `pandas`, bringing the catalog to **623 domain rules across 42 active packs** plus 2 inline suppression checks (625 total):
  - `polars`: `polars/polars-eager-read-before-query`, `polars/single-row-materialization`, `polars/polars-search-sorted-list-target`, `polars/polars-non-scalar-expr-argument`, `polars/polars-list-to-struct-explicit-fields`.
  - `python`: `python/front-pop-in-loop`, `python/tuple-concat-in-loop`, `python/sqlite-connect-keyword-arguments`, `python/temporary-directory-discarded-owner`.
  - `sklearn`: `sklearn/cross-val-predict-time-series-split`, `sklearn/target-encoder-fit-then-transform`, `sklearn/pairwise-distance-reduction`.
  - `numpy`: `numpy/dense-identity-row`, `numpy/ufunc-where-without-out`.
  - `pandas`: `pandas/eager-series-default-in-loop`, `pandas/to-datetime-numeric-format`.
- Support for first-party native rules in `tests/fixtures/curated/rules-native.json` under the existing golden test contract.

### Changed

- Unified pack registration and hook dispatch via `define_packs!`, shared common keyword/identifier edit guards across packs, removed unused Python version configuration and v0.4.0 leftovers, and covered macro-declared pack modules in formatting checks.

### Fixed

- Tightened 17 existing rules and autofixes across `pandas`, `sklearn`, `scipy`, `polars`, `numpy`, and `python`:
  - `pandas`: skip `pandas/object-dtype-check` on proven `pd.Index` control-flow guards, skip `pandas/filter-items` rewrites on boolean label lists, and flag ineffective chained-assignment options in `pandas/deprecated-in-pandas-3`.
  - `sklearn`: stop `sklearn/score-after-predict` from reusing predictions across refits, drop `use_legacy_attributes=True` from `sklearn/deprecated-in-sklearn` `LogisticRegressionCV` edits, and clarify fold scores vs out-of-fold predictions in `sklearn/manual-cv-loop`.
  - `scipy`: skip starred `zoom` calls and fix `anderson`/`gmres` handling in `scipy/default-that-warns`, stop recommending unsupported `atol` for MINRES in `scipy/removed-keyword`, qualify `scipy/rng-keyword` stream warnings, and point `scipy/legacy-signal` COLA advice to the dual-window test.
  - `polars`: restrict `polars/polars-silent-dtype-coercion` to proven Polars receivers and clarify local scope lookup in `polars/polars-sql-frame-globals`.
  - `numpy`: preserve supported `MaskedArray.ptp` calls in `numpy/removed-in-numpy-2` and flag direct sets passed to `np.isin` in `numpy/iterator-to-array`.
  - `python`: guard `python/toml-without-tomllib` rewrites to `tomllib`-supported names, preserve comments in `python/strptime-without-fromisoformat` edits, and clarify `python/monotone-product-filter` combination advice.

## [0.4.0] - 2026-12-30

### Changed

- Consolidated integration tests into a single `tests/it` harness and trimmed default dev/test debug info, shrinking local `target/` builds by ~10x (#89).
- Sped up `python/repeated-block` matching (#94), eliminated per-file path canonicalization on single-root walks and NumPy/checker hot-path overhead, and bounded `--jobs` worker pools (#96).
- Switched CI and release pipelines back to standard free GitHub-hosted runners.

### Removed

- Shelved the experimental `typed` feature (`xpx-typed`, `ty`/`Salsa` integration, bundled stubs, and 60 typed rules), custom `[tool.xpx.policy]`/`[tool.xpx.architecture]`/`[tool.xpx.canonical-apis]` rules, and `--since <GIT_REF>` in-memory Git comparison. The full pre-cut history is preserved at the `archive/typed` Git tag.
- Stripped bespoke non-core subsystems and dependencies (`xpx server` LSP, `--baseline`/`--write-baseline`, `--target` library upgrade reports, PEP 440/508 version resolver, `.ipynb` notebook parser, `python/source-derived-name`, `xpx rule` embedded JSON docs, `feature-engineering`/`time-series` packs, SARIF/GitHub formatters, `--diff`, and Criterion benchmarks). Core `xpx` is now a pure Astral-backed CLI with 607 domain rules across 42 packs plus 2 inline suppression checks.

## [0.3.1] - 2026-12-29

### Added

- Add the four behavioral rules from Phase 1 of the [behavioral roadmap](https://github.com/bjoernaagaard/xpx/blob/v0.3.1/docs/behavioral-roadmap.md), bringing the catalog to 608 domain rules across 42 active packs (#13, #64):
  - `optimize/repeated-mask` (first rule in the always-active `optimize` pack) flags identical boolean masks computed more than once in one straight-line block and offers an unsafe fix hoisting the mask to a local variable.
  - `pandas/step-reads-later-column` flags a pipeline step reading a column before a later step joins it.
  - `pandas/step-joins-existing-column` flags a pipeline step joining a column added by an earlier step.
  - `python/mock-return-echo` flags undecorated, fixture-free tests that only assert a local mock's literal `return_value`.

## [0.3.0] - 2026-12-29

### Added

- Gate new findings in CI with `xpx check --since <GIT_REF>` or portable JSON baselines via `--write-baseline <PATH>` and `--baseline <PATH>`. `--prune-baseline` warns about stale entries without editing the file. Git comparison follows renames, checks whole files, and counts each effective severity separately (#22, #62).
- Analyze nbformat 4 Jupyter notebooks (`.ipynb`) read-only across files, directory scans, and stdin (`--stdin-filename <NAME>.ipynb`). Imports and names resolve across all Python cells, and every output format reports cell-relative locations (#23, #60).
- Explain rules offline via `xpx rule <id>` (text and JSON), embedding full explanations, fix advice, and before/after examples (#19, #58).
- Limit worker threads via `-j` / `--jobs <N>` on `xpx check`, defaulting to `RAYON_NUM_THREADS` or available CPU count (#29, #58).
- Add Phase 2A type-analysis helpers (`key_provenance`, `numpy_facts`, `module_effects`) and expanded stubs behind the experimental `--features typed` Cargo feature (#12, #51).

### Changed

- Directory scans now include `.ipynb` files. `--fix` and `--diff` report an `io-error` and exit with code `2` when a run encounters a notebook; add `extend-exclude = ["*.ipynb"]` to skip notebooks while fixing (#23, #60).
- Rewrote `README.md` and `docs/behavioral-roadmap.md` in plain language with Mermaid diagrams, plus a diff example in `README.md` (#63).

## [0.2.0] - 2026-12-28

### Added

- 46 new rules that run without type inference, including six new packs (`coreforecast`, `hierarchicalforecast`, `mlforecast`, `statsforecast`, `statsmodels` and `utilsforecast`). Together with `python/source-derived-name`, this brings the total from 557 to 604 analysis rules across 41 active packs (#47, #50, #52).
- Project settings in `xpx.toml` or `pyproject.toml` under `[tool.xpx]`. Use `--config` or `--no-config` to override discovery. Configure rule selection, per-file ignores, severity overrides, exclusions, output, fix safety, Python versions and CI thresholds (#6, #39).
- Inline `# xpx: ignore[pack/rule]` comments suppress both reports and fixes. Two additional checks, `xpx/invalid-suppression` and `xpx/unused-suppression`, flag mistakes (#6, #42).
- `python/source-derived-name` checks identifiers against configured words, author surnames and title acronyms collected across the project under `[tool.xpx.references]` (#42).
- `xpx rules --format json`, filters by pack, default severity and fix availability, and `xpx rule <id>` for individual rule metadata. `xpx check --statistics` counts findings and fixable findings by rule (#19, #49).
- GitHub Actions annotations with `--format github` and SARIF 2.1.0 logs with `--format sarif`, including stable line fingerprints, Unicode positions and tool notifications (#21, #49, #54).
- Check piped code with `xpx check - --stdin-filename <PATH>`. Add `--fix` to write the resulting Python source to stdout and diagnostics to stderr without changing files on disk (#49, #54).
- Preview fixes as unified diffs with `--diff`. Use `--show-fixes` for suggested patches in pretty output or per-rule summaries on stderr when applying or previewing fixes. JSON diagnostics now include fix applicability, edit ranges and replacement text (#20, #53).
- Declared minimum versions from `[project].dependencies` and explicit `[tool.xpx.library-versions]` overrides can make eligible fixes safe across 22 rules. Each file uses its nearest Python project boundary (#7, #48, #52).
- Experimental Cargo feature `typed` for Astral's ty integration and `--type-check auto|off`. PyPI wheels ship only the pure analyzer (#41, #47).
- Vendored golden fixtures and required CI coverage for diagnostics and autofixes (#10, #43). GitHub Releases now use this changelog. When configured, the release workflow triggers the wheel-only [pre-commit mirror](https://github.com/bjoernaagaard/xpx-pre-commit) after PyPI publication (#11, #44).
- A [roadmap for 33 proposed behavioral rules](https://github.com/bjoernaagaard/xpx/blob/v0.2.0/docs/behavioral-roadmap.md) records which checks to implement, defer or drop (#13, #57).

### Changed

- Some NumPy fixes are now withheld when they would rely on a conditional import that might never run (#40).
- `python/citation-outside-references` now requires `citation-paths` under `[tool.xpx.references]`. Directory scans skip common build, cache and environment directories by default (#39).
- `sklearn/removed-in-sklearn` now requires a declared scikit-learn floor for safe loss and criterion renames (1.0 for squared and absolute error, 1.1 for log loss) and removal of `AdaBoostClassifier(algorithm="SAMME")` (1.6) (#48).
- Reduced repeated work in `python/repeated-block` and cached binding and rename checks per file (#40, #55).
- Enabled fat LTO and a single code generation unit for releases. The stripped Linux binary is about 9.8 MiB, below the 12 MiB CI limit (#49, #56).

### Fixed

- Isolated import fixes across rules so alias renames cannot leave other edits with unbound names. Renames now account for collisions with Unicode-equivalent names (#40, #55).
- Fixed missed `mapie/aci-without-infinite-bounds` reports after reassignment through `fit` and `numpy/growth-in-loop` reports for branched concatenations. Both cases came from comparisons with `xpd` 12.4.0 (#31, #45).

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

[Unreleased]: https://github.com/bjoernaagaard/xpx/compare/v0.9.0...HEAD
[0.9.0]: https://github.com/bjoernaagaard/xpx/compare/v0.8.0...v0.9.0
[0.8.0]: https://github.com/bjoernaagaard/xpx/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/bjoernaagaard/xpx/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/bjoernaagaard/xpx/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/bjoernaagaard/xpx/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/bjoernaagaard/xpx/compare/v0.3.1...v0.4.0
[0.3.1]: https://github.com/bjoernaagaard/xpx/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/bjoernaagaard/xpx/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/bjoernaagaard/xpx/compare/v0.1.1...v0.2.0
[0.1.1]: https://github.com/bjoernaagaard/xpx/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/bjoernaagaard/xpx/releases/tag/v0.1.0
