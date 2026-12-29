# Roadmap for the `extra/behavioral` rules

Issue: [#13](https://github.com/bjoernaagaard/xpx/issues/13). Evaluated on 2026-12-28 against `xpx` at `064f21b`.

`xpx` plans to port 6 of the 33 behavioral rules, drop 10 already owned by maintained tools (or outside Python), and defer 17 until real-repository measurements prove acceptable precision.

```mermaid
flowchart LR
    All["33 behavioral specs"] --> Port["Port 6"]
    All --> Drop["Drop 10 (owned by maintained tools)"]
    All --> Defer["Defer 17 (needs precision >= 90%)"]
    Port --> P1["Phase 1: 4 pure rules"]
    Port --> P2["Phase 2: 1 config rule (#33)"]
    Port --> P3["Phase 3: 1 resolver rule (#12 / #35)"]
```

## Summary

### Verdicts by pack

| Pack | Rules | Port (pure) | Port (config -> #33) | Port (module resolution -> #12/#35) | Drop | Defer |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `untangle` | 20 | 0 | 0 | 1 | 8 | 11 |
| `optimize` | 5 | 1 | 0 | 0 | 1 | 3 |
| `python` | 4 | 1 | 1 | 0 | 0 | 2 |
| `harden` | 2 | 0 | 0 | 0 | 1 | 1 |
| `pandas` | 2 | 2 | 0 | 0 | 0 | 0 |
| **Total** | **33** | **4** | **1** | **1** | **10** | **17** |

### Recommended phases

| Phase | Rules | Depends on | Exit condition |
| --- | --- | --- | --- |
| 1. Pure | `pandas/step-reads-later-column`, `pandas/step-joins-existing-column`, `optimize/repeated-mask`, `python/mock-return-echo` | Behavioral specs in the vendored golden catalog (`tests/fixtures/curated/rules-behavioral.json`) | Implemented for the release after 0.3.0. Golden gate passes; `python/mock-return-echo` ships with its own unit tests because the corpus carries no marker for it |
| 2. Config | `python/canonical-api` | #33 | `[tool.xpx.canonical-apis]` exempts the owning module and tests per entry |
| 3. Module resolution | `untangle/dotted-symbol-alias` | Module resolver from #12, shared with #35 | Aliases of third-party modules produce no finding |
| 4. Re-measure | The 17 deferred rules, starting with `untangle/unread-init-param` once #12 provides types | Phases 1 to 3 | Each rule clears the [bar for deferred rules](#bar-for-deferred-rules) or closes as not planned |

### Rules not to port

| Rule | Owner | Replacement |
| --- | --- | --- |
| `untangle/unused-dependency` | `deptry` | `DEP002` |
| `untangle/unreferenced` | `vulture` | Default run with a whitelist for dynamic uses |
| `untangle/orphaned-module` | `jscpd` | `jscpd --dead-code` ("Unused files") |
| `untangle/duplicate-definition` | `jscpd` | `jscpd --similarity`, or `--ignore-identifiers` for renamed copies |
| `untangle/import-cycle` | Pyright | `reportImportCycles` |
| `untangle/package-cycle` | `import-linter` | `acyclic_siblings` contract |
| `untangle/bypassed-package-facade` | `import-linter` | `protected` contract per facade |
| `optimize/materialized-for-one` | Ruff | `FURB192` and `RUF015`, plus shipped `pandas/sort-then-head` and `numpy/reduce-last` |
| `untangle/intra-package-private-import` | Pyright | `reportPrivateUsage` |
| `harden/disabled-test` | Biome (JavaScript) | `noSkippedTests` and `noFocusedTests`; shipped `python/test-skip` covers Python |

Cycle checks and facade protection belong inside a future #35 contract engine as contract kinds. Separate standalone rules are unnecessary.

## Classification of all 33 rules

Every behavioral spec defines a single variant. The **Fix** column records the spec metadata:

- `safe` or `unsafe` matches the declared `fix_safety`.
- `plan` marks a refactoring plan intended for `xpd check --plan`. `xpx` has no `--plan` command, so plan-only ports report without an autofix.

The **Dependency** column uses four scope labels:

- **Single-module:** AST and semantic model of one file (`ruff_python_semantic`, `Checker`).
- **Project config:** A table in `pyproject.toml` or `xpx.toml` (#33).
- **Cross-file:** Import graph, module resolution, or types (`ty_module_resolver`, `ruff_db`, `ty_python_semantic`).
- **Out of scope:** Non-Python analysis or a whole-project check outside a linter.

| # | Rule | Reports | Severity | Fix | Dependency | Verdict |
| ---: | --- | --- | --- | --- | --- | --- |
| 1 | `untangle/bypassed-package-facade` | Import reaching past a package whose `__init__.py` defines a static `__all__` | warning | unsafe, plan | Cross-file | Drop (owned by `import-linter`) |
| 2 | `untangle/colliding-export` | Same public top-level name exported in two or more modules | info | plan | Cross-file | Defer (needs real-repo precision evidence) |
| 3 | `untangle/default-argument` | Literal keyword argument equal to the callee's default | warning | safe | Cross-file | Defer (needs real-repo precision evidence) |
| 4 | `untangle/dotted-symbol-alias` | Module-level `name = mod.attr` where `mod` is a project module | warning | plan | Cross-file | Port (module resolution -> #12/#35) |
| 5 | `untangle/dual-surface-forwarder` | Exported method or function forwarding directly to another export of the module | warning | plan | Single-module | Defer (needs real-repo precision evidence) |
| 6 | `untangle/duplicate-definition` | Functions or classes sharing 80% or more of their normalized code | warning | plan | Cross-file | Drop (owned by `jscpd`) |
| 7 | `untangle/import-cycle` | Strongly connected modules in the import graph | warning | unsafe | Cross-file | Drop (owned by Pyright) |
| 8 | `untangle/inline-exported-expression` | Expression repeating the formula of an exported function | warning | unsafe, plan | Cross-file | Defer (needs real-repo precision evidence) |
| 9 | `untangle/inline-project-helper` | Condition repeating a project predicate or a configured validator | warning | unsafe, plan | Cross-file; Project config for validators | Defer (needs real-repo precision evidence) |
| 10 | `untangle/intra-package-private-import` | `_private` symbol imported from a public sibling module | warning | plan | Cross-file (package layout) | Drop (owned by Pyright) |
| 11 | `untangle/orphaned-module` | Production module with no importers | hint | plan | Cross-file | Drop (owned by `jscpd`) |
| 12 | `untangle/package-cycle` | Sibling packages importing each other in any scope | warning | plan | Cross-file | Drop (owned by `import-linter`) |
| 13 | `untangle/private-import-reexport` | Private import with a proven public re-export | warning | plan | Cross-file | Defer (needs real-repo precision evidence) |
| 14 | `untangle/reexport-compat-module` | Module whose only body statements re-export other project modules | warning | plan | Cross-file | Defer (needs real-repo precision evidence) |
| 15 | `untangle/single-use-helper` | Sole call of a short unexported helper | warning | plan | Cross-file | Defer (needs real-repo precision evidence) |
| 16 | `untangle/single-use-module` | Module with one production importer | hint | unsafe | Cross-file | Defer (needs real-repo precision evidence) |
| 17 | `untangle/single-use-wrapper` | Thin wrapper with one call site | hint | unsafe, plan | Cross-file | Defer (needs real-repo precision evidence) |
| 18 | `untangle/unread-init-param` | `__init__` parameter stored on `self` and never read | warning | plan | Cross-file | Defer (needs real-repo precision evidence) |
| 19 | `untangle/unreferenced` | Definition with no references | warning | plan | Cross-file | Drop (owned by `vulture`) |
| 20 | `untangle/unused-dependency` | Declared distribution with no imports | warning | plan | Cross-file, project metadata (out of scope) | Drop (owned by `deptry`) |
| 21 | `optimize/linear-scan-in-loop` | Membership test against a list, or a frame filter, inside a loop | warning | unsafe | Single-module | Defer (needs real-repo precision evidence) |
| 22 | `optimize/loop-invariant-call` | Call in a loop reading nothing the loop mutates | warning | unsafe, plan | Single-module | Defer (needs real-repo precision evidence) |
| 23 | `optimize/materialized-for-one` | Sort or materialized collection read for one element | warning | unsafe, plan | Single-module | Drop (owned by Ruff) |
| 24 | `optimize/repeated-call` | Identical call repeated in a function with no intervening write | warning | unsafe, plan | Single-module | Defer (needs real-repo precision evidence) |
| 25 | `optimize/repeated-mask` | Identical boolean mask repeated in a function with no intervening write | warning | unsafe | Single-module | Port (pure) |
| 26 | `python/canonical-api` | External API with a declared project replacement | warning | plan | Project config | Port (config -> #33) |
| 27 | `python/default-only-subclass` | Subclass overriding only defaults | warning | plan | Single-module | Defer (needs real-repo precision evidence) |
| 28 | `python/mock-return-echo` | Test asserting only the `return_value` of its own mock | warning | plan | Single-module | Port (pure) |
| 29 | `python/staticmethod-namespace-class` | Class holding only two or more static methods | warning | plan | Single-module | Defer (needs real-repo precision evidence) |
| 30 | `harden/disabled-test` | Skipped or exclusive test in JavaScript, Go, or Rust | warning | unsafe | Out of scope | Drop (owned by Biome) |
| 31 | `harden/flaky-test-heuristic` | Unseeded randomness, clock read, or rerun decorator in a test | hint | unsafe | Single-module | Defer (needs real-repo precision evidence) |
| 32 | `pandas/step-joins-existing-column` | Pipeline step joining a column added by an earlier step | error | plan | Single-module | Port (pure) |
| 33 | `pandas/step-reads-later-column` | Pipeline step reading a column joined by a later step | error | plan | Single-module | Port (pure) |

## Evidence and precision risk

Site counts come from a throwaway Python prototype run across 26 installed packages (see [Method](#method)). The prototype approximates each spec, so treat site counts as orders of magnitude.

"None found" indicates no tool listed under [Method](#method) reports the pattern.

### Port

| Rule | Tool overlap | Precision risk and required scope |
| --- | --- | --- |
| `pandas/step-reads-later-column` | None found. | **Low.** Every unconditional read and suffix-free later `join` guarantees a runtime error: the early read raises `KeyError`, or the `join` raises `ValueError` when the column already exists. Both marked fixtures raised `KeyError`, and passing the column upfront raised `ValueError`. Exclusions: skip branches (such as `if "cost" in frame`), loops, `try` blocks, computed column names, and joins passing `suffixes`, `lsuffix`, `rsuffix`, extra positional args, `*args`, or `**kwargs`. Treat renames, drops, and unknown steps as unknown columns. Summaries stay within one module. |
| `pandas/step-joins-existing-column` | None found. | **Low.** Guaranteed `ValueError` within the same scope; both marked fixtures raised it. Apply identical exclusions and share the step summary with `pandas/step-reads-later-column`. |
| `optimize/repeated-mask` | None found. | **Low** within one straight-line block (48 sites across 7 packages, all real repeats); **high** across branches because masks in opposite `if` arms run once. Invalidate matches on writes to any operand, aliased writes to the same array, or mutating calls. Compare expressions via `ComparableExpr`. |
| `python/mock-return-echo` | None found. Ruff `PGH005` flags uncalled or nonexistent mock assertions (such as `m.assert_called`), a separate defect. | **Low.** Exact structural shape with 0 sites across 3,781 test-side modules; expect findings mainly in generated tests. |
| `python/canonical-api` | Partial. Ruff `TID251` resolves aliases such as `st.norm.ppf`, yet flags the owning module too, and `per-file-ignores` can only disable `TID251` for a whole file. | **Low.** Project config declares the exact mapping without inference. |
| `untangle/dotted-symbol-alias` | None found for used aliases. Shipped `python/symbol-alias` skips `name = mod.attr`. | **Low** with modest volume (13 sites in 4 packages). Shipped `python/symbol-alias` enforces the same single-module policy; shipping a separate rule keeps `python/symbol-alias` free of resolver dependencies. |

### Drop

| Rule | Owner behavior | Remaining gaps in owner |
| --- | --- | --- |
| `untangle/unused-dependency` | `deptry` reports `DEP002` for unused `httpx` and unused extras. | Config-file and plugin references require `per_rule_ignores`. |
| `untangle/unreferenced` | `vulture` flags `unused_helper` in `samples/untangle/main.py`. | Names invoked from YAML or shell scripts require a whitelist. |
| `untangle/orphaned-module` | `jscpd --dead-code` flags `samples/untangle/orphan_util.py` as unused and recognizes `[project.scripts]` entry points. | External config references (such as `compose.yaml`) are unseen; imported modules unreachable from entry points still report. |
| `untangle/duplicate-definition` | `jscpd --similarity` and `jscpd --ignore-identifiers` catch renamed copies of a 13-line function. | Domain exemptions (such as `np.asarray` wrappers) are absent; short copies require lower thresholds (`--min-tokens 12 --min-lines 2`). |
| `untangle/package-cycle` | `acyclic_siblings` models each package child as one node, matching method-level and `TYPE_CHECKING` cycles from the spec. | Also flags cycles between flat modules (covered by `import-cycle` in the spec). |
| `untangle/import-cycle` | Pyright `reportImportCycles` flags `samples/untangle/cycle_a.py` plus `__init__.py`, function-level, and `TYPE_CHECKING` cycles, naming every file in the chain. | Disabled by default. `import-linter` misses `__init__.py` cycles and Pylint `R0401` can blame an unrelated module. Import-time cycle checks belong in #35 (9 of 12 tested packages contain one). |
| `untangle/bypassed-package-facade` | `import-linter` `protected` contracts catch `from pkg.curves.steps import Steps`. | Facades must be declared explicitly; automatic `__all__` discovery is noisy (8,651 sites across 15 packages). |
| `optimize/materialized-for-one` | Ruff `FURB192` flags `sorted(x)[0]` (the sole golden marker) and `sorted(x)[-1]`; `RUF015` flags `list(x)[0]`. Shipped `pandas/sort-then-head` covers `sort_values(...)` with `.head(n)`, `.tail(n)`, `.iloc[0]`, or `.iloc[-1]`; `numpy/reduce-last` covers `np.cumsum(x)[-1]`. | Leaves out `argsort()[0]`, `x.cumsum()[-1]`, `diff(...)[0]`, bare `.head()`/`.tail()`, and some sort keys and orders, such as `by=`, an explicit `ascending=True`, a descending `.tail(n)`, or several columns (3 sites across 2 packages for the first two). Spec also lists `arr.sort()[0]`, which raises `TypeError` in NumPy. |
| `untangle/intra-package-private-import` | Pyright `reportPrivateUsage` catches `from pkg.capital import _check_limits`; Ruff `PLC2701` (preview) flags cross-package private imports. | Pyright also flags private imports from `_private` modules, imports in `__init__.py` and tests, and private attribute access, staying off in `basic`/`standard` modes. The pattern hit 2,728 sites in 24 packages; #33 `ban-imports` allows narrower bans. |
| `harden/disabled-test` | Biome `noSkippedTests` catches `test.skip` in `disabled.test.js` and `noFocusedTests` catches `test.only`. Shipped `python/test-skip` handles Python. | Biome skips `test.todo`, Go, and Rust; `xpx` analyzes Python only. |

### Defer

| Rule | Tool overlap | Missing precision evidence |
| --- | --- | --- |
| `untangle/colliding-export` | None found. | Style preference: 926 colliding names appeared across 22 packages, and module import paths disambiguate them. |
| `untangle/default-argument` | Partial per-function rules: Ruff `UP015` (`open("x", mode="r")`), `UP012` (`"x".encode(encoding="utf-8")`), and shipped `arch/reindex-is-default`. | Conflicts with shipped rules such as `pandas/pivot-table-default-mean`, which requests explicit `aggfunc="mean"`. A `safe` fix also breaks when library defaults shift (as documented in `linearmodels/kernel-default-bandwidth`). |
| `untangle/dual-surface-forwarder` | Partial. Shipped `python/pass-through-function` flags single-return class-plus-method forwarders outside `__all__`. | 63 sites across 10 packages, largely intentional dual APIs such as `scipy.signal.lti.bode` / `bode` and `django.core.signing.dumps`. |
| `untangle/inline-exported-expression` | None found. | Requires a custom algebraic normalizer and name-similarity heuristics with zero golden markers in the corpus. |
| `untangle/inline-project-helper` | None found. | Requires a Boolean normalizer and validator data-flow model with zero golden markers. |
| `untangle/private-import-reexport` | Partial. `import-linter` `private_modules` catches external imports of private modules; Ruff `PLC2701` catches cross-package private names. | 276 sites in 5 of 12 packages (`private_modules` catches 18). The prototype omitted cycle and intentional-internal exclusions, leaving real precision unknown. |
| `untangle/reexport-compat-module` | Partial. Shipped `python/import-alias` and Ruff `PLC0414` flag `from pkg.dal import x as x` without detecting whole re-export modules. | 71 sites in 13 packages, including deliberate API surfaces (`pandas/tseries/api.py`) and deprecation shims kept until major releases. |
| `untangle/single-use-helper` | None found. | 1,861 sites across 26 packages; named helper functions often improve clarity over inlined code. |
| `untangle/single-use-module` | None found. | 1,822 sites across 26 packages; one importer is routine behind a package facade. |
| `untangle/single-use-wrapper` | None found; shipped `python/pass-through-function` handles pure forwards. | Unmeasured separately; shares `single-use-helper`'s weakness because call count measures nothing about readability. |
| `untangle/unread-init-param` | Partial. `vulture` catches `self._tol = tol` while missing `self.dead = dead` (parameter read counts as name use); Ruff `ARG002` sees the parameter as used. | 22 sites in 10 packages with at least 4 false positives (`django` sets `allow_reuse_address` for a stdlib base class; 3 sites write to properties; `rich`'s `locals_hide_dunder` is a true hit). Types from #12 can filter base-class and property attributes, leaving public user-read attributes as a residual risk. |
| `optimize/linear-scan-in-loop` | Partial. Ruff `PLR6201` (preview) catches list literals (including `optimize/patterns.py:63`); shipped `numpy/mask-per-label` and `pandas/lookup-per-row` catch some frame filters. `list(lookup)` on line 25 and plain pandas `for`-loop filters remain uncovered. | Local membership-only lists hit 16 sites in 9 packages, and source alone reveals nothing about list length. Porting only the uncovered subset fails the golden gate, which expects list literals too. |
| `optimize/loop-invariant-call` | Partial. `perflint` `W8201` covers the pattern (last released 2024-01-10); Ruff has no match. | Purity is unprovable statically: 5,344 unknown-purity calls and 883 allowlisted calls appeared, while golden markers require flagging an unknown `compute(base)`. |
| `optimize/repeated-call` | None found. | Same purity barrier: 12,483 unknown calls and 3,583 allowlisted calls (such as `len(x)`), while golden markers require flagging `compute(value)`. |
| `python/default-only-subclass` | Partial. Pylint `W0246` flags pass-through `__init__` overrides while ignoring fixed arguments and class attributes. | 715 sites across 21 packages; class attributes serve as primary extension points in frameworks such as `django` migrations and `sqlalchemy` types. |
| `python/staticmethod-namespace-class` | None found. | 9 sites in 5 packages, mostly interface implementations via inheritance; a viable port must require classes without base classes. |
| `harden/flaky-test-heuristic` | Partial. Shipped `python/test-rerun` covers reruns; Ruff `NPY002` and shipped `numpy/legacy-random` cover global NumPy draws; Ruff `S311` flags stdlib draws; `sklearn/missing-random-state` and `arch/arch-unseeded-draws` cover library seeds; `DTZ005` covers naive `datetime.now()`; `numpy/rng-in-loop` covers looped `default_rng()`. Unseeded `default_rng()` outside loops has no owner. | 1,806 global draws, 275 unseeded generators, and 36 clock reads in tests; static syntax cannot separate flaky tests from property checks valid for any input. |

### Bar for deferred rules

Port a deferred rule only when every condition below passes:

1. Measurement covers at least three application repositories alongside libraries (the initial corpus contained libraries only).
2. Human review inspects at least 30 sites (or all sites when fewer exist) and accepts at least 90% as worth fixing.
3. Re-checking current tool versions confirms no maintained tool has adopted the check.

Phases 1 to 3 bypass the bar because their findings are guaranteed failures, exact patterns, or explicit project configuration.

`optimize/linear-scan-in-loop`, `optimize/loop-invariant-call`, and `optimize/repeated-call` require an extra scope decision because narrower variants fail the existing golden markers.

## Constraints for the ports

- **Golden coverage:** Only 8 of the 33 rules carry a positive `# xpd:` marker (the 5 `optimize` rules, the 2 `pandas` rules, and `untangle/default-argument`). Every other port needs dedicated fixtures and an entry in `RULES_WITHOUT_POSITIVE_MARKERS`; corpus samples stay untouched.
- **Pack gate:** `optimize/patterns.py` contains no imports, so the `optimize` pack must run unconditionally like `python`.
- **Partial scans:** Whole-program absence checks (such as `untangle/unread-init-param`) misfire on changed-file slices from pre-commit hooks and must run on whole-project scans only.
- **Single import resolver:** Collect imports during the existing AST walk and resolve them via `ty_module_resolver`.
- **Skip `ruff_graph` for #35:** Published `0.0.25` re-parses every file, drops import locations, includes function-level imports unconditionally, and pulls in `ruff_linter`.

## Method

1. Audited all 33 specs in `extra/behavioral/` and fixtures in `samples/{equiv,graph,harden,optimize,pandas,pipeline,python,untangle}`.
2. Built minimal reproduction projects from spec examples and ran each candidate tool against both reproductions and corpus fixtures.
3. Executed the marked `pandas` pipelines directly to confirm runtime exceptions.
4. Ran the measurement prototype over 9,601 modules (5,820 production, 3,781 test-side) across 26 packages, including `scikit-learn`, `scipy`, `pandas`, `statsmodels`, `sympy`, `django`, and `sqlalchemy`.

| Tool | Version | Release date |
| --- | --- | --- |
| Ruff | 0.17.8 | 2026-12-17 |
| `deptry` | 0.25.1 | 2026-03-18 |
| `import-linter` | 2.18 | 2026-12-17 |
| `vulture` | 2.16 | 2026-03-25 |
| `jscpd` | 5.5.0 | 2026-12-28 |
| Pylint | 4.2.1 | 2026-12-20 |
| Pyright | 1.1.414 | 2026-09-10 |

Biome ran on a JavaScript test for `harden/disabled-test`. Shipped `xpx` rules were checked with a release binary.

Prototype limits: matching used identifier spelling (without symbol resolution), and excluded `untangle/default-argument`, `untangle/inline-exported-expression`, `untangle/inline-project-helper`, `untangle/single-use-wrapper`, and the two `pandas` rules.
