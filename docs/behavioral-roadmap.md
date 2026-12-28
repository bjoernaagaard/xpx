# Roadmap for the `extra/behavioral` rules

Issue: [#13](https://github.com/bjoernaagaard/xpx/issues/13). Evaluated on 2026-12-28 against `xpx` at `064f21b`.

Port 6 of the 33 rules. Drop 10 that a maintained tool already owns, or that do not concern Python. Defer 17 until a measurement on real repositories shows an acceptable precision.

## Summary

### Verdicts by pack

| Pack | Rules | Port (pure) | Port (config -> #33) | Port (graph/typed -> #34/#35) | Drop | Defer |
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
| 1. Pure | `pandas/step-reads-later-column`, `pandas/step-joins-existing-column`, `optimize/repeated-mask`, `python/mock-return-echo` | The behavioral specs in the vendored golden catalog. `tests/golden.rs` loads only the pure and fact-gated catalogs. | Golden gate passes. `python/mock-return-echo` also needs its own fixture, because the corpus has no marker for it. |
| 2. Config | `python/canonical-api` | #33 | `[tool.xpx.canonical-apis]` exempts the owning module and tests per entry. |
| 3. Module resolution | `untangle/dotted-symbol-alias` | The module resolver from #12, shared with #35 | An alias of a third-party module produces no finding. |
| 4. Measure again | The 17 deferred rules, starting with `untangle/unread-init-param` once #12 provides types | Phases 1 to 3 | Each rule meets the [bar for deferred rules](#bar-for-deferred-rules), or is closed as not planned. |

### Rules not to port

| Rule | Owner | Use instead |
| --- | --- | --- |
| `untangle/unused-dependency` | `deptry` | `DEP002` |
| `untangle/unreferenced` | `vulture` | Default run, with a whitelist for dynamic uses |
| `untangle/orphaned-module` | `jscpd` | `jscpd --dead-code`, "Unused files" |
| `untangle/duplicate-definition` | `jscpd` | `jscpd --similarity`, or `--ignore-identifiers` for renamed copies |
| `untangle/import-cycle` | Pyright | `reportImportCycles` |
| `untangle/package-cycle` | `import-linter` | `acyclic_siblings` contract |
| `untangle/bypassed-package-facade` | `import-linter` | `protected` contract for each facade |
| `optimize/materialized-for-one` | Ruff | `FURB192` and `RUF015`, plus the shipped `pandas/sort-then-head` and `numpy/reduce-last` |
| `untangle/intra-package-private-import` | Pyright | `reportPrivateUsage` |
| `harden/disabled-test` | Biome, for JavaScript | `noSkippedTests` and `noFocusedTests`. The shipped `python/test-skip` covers Python. |

If #35 later ships its own contract engine, cycle checks and facade protection belong there as contract kinds. They do not need separate rules.

## Classification of all 33 rules

Every spec has exactly one variant. The Fix column gives the spec metadata and documentation:

- `safe` or `unsafe` is the declared `fix_safety`.
- `plan` means that the spec describes a refactoring plan for `xpd check --plan`. `xpx` has no such command, so a port of a rule with only a plan reports without a fix.

The Dependency column uses these labels:

- **Single-module**: AST and semantic model of one file (`ruff_python_semantic`, `Checker`).
- **Project config**: a table in `pyproject.toml` or `xpx.toml` (#33).
- **Cross-file**: import graph, module resolution or types (`ty_module_resolver`, `ruff_db`, `ty_python_semantic`).
- **Out of scope**: not Python analysis, or a whole-project job outside a linter.

| # | Rule | Reports | Severity | Fix | Dependency | Verdict |
| ---: | --- | --- | --- | --- | --- | --- |
| 1 | `untangle/bypassed-package-facade` | Import that reaches past a package whose `__init__.py` has a static `__all__` | warning | unsafe, plan | Cross-file | Drop (owned by `import-linter`) |
| 2 | `untangle/colliding-export` | Same public top-level name in two or more modules | info | plan | Cross-file | Defer (needs real-repo precision evidence) |
| 3 | `untangle/default-argument` | Literal keyword argument equal to the callee's default | warning | safe | Cross-file | Defer (needs real-repo precision evidence) |
| 4 | `untangle/dotted-symbol-alias` | Module-level `name = mod.attr` where `mod` is a project module | warning | plan | Cross-file | Port (graph/typed -> #35) |
| 5 | `untangle/dual-surface-forwarder` | Exported method or function that only forwards to another export of the module | warning | plan | Single-module | Defer (needs real-repo precision evidence) |
| 6 | `untangle/duplicate-definition` | Functions or classes that share 80% or more of their normalized code | warning | plan | Cross-file | Drop (owned by `jscpd`) |
| 7 | `untangle/import-cycle` | Strongly connected modules in the import graph | warning | unsafe | Cross-file | Drop (owned by Pyright) |
| 8 | `untangle/inline-exported-expression` | Expression that repeats the formula of an exported function | warning | unsafe, plan | Cross-file | Defer (needs real-repo precision evidence) |
| 9 | `untangle/inline-project-helper` | Condition that repeats a project predicate or a configured validator | warning | unsafe, plan | Cross-file, and Project config for validators | Defer (needs real-repo precision evidence) |
| 10 | `untangle/intra-package-private-import` | `_private` symbol imported from a public sibling module | warning | plan | Cross-file (package layout) | Drop (owned by Pyright) |
| 11 | `untangle/orphaned-module` | Production module that nothing imports | hint | plan | Cross-file | Drop (owned by `jscpd`) |
| 12 | `untangle/package-cycle` | Sibling packages that import each other, in any scope | warning | plan | Cross-file | Drop (owned by `import-linter`) |
| 13 | `untangle/private-import-reexport` | Private import that has a proven public re-export | warning | plan | Cross-file | Defer (needs real-repo precision evidence) |
| 14 | `untangle/reexport-compat-module` | Module that only re-exports other project modules | warning | plan | Cross-file | Defer (needs real-repo precision evidence) |
| 15 | `untangle/single-use-helper` | Only call of a short unexported helper | warning | plan | Cross-file | Defer (needs real-repo precision evidence) |
| 16 | `untangle/single-use-module` | Module with one production importer | hint | unsafe | Cross-file | Defer (needs real-repo precision evidence) |
| 17 | `untangle/single-use-wrapper` | Thin wrapper with one call site | hint | unsafe, plan | Cross-file | Defer (needs real-repo precision evidence) |
| 18 | `untangle/unread-init-param` | `__init__` parameter stored on `self` and never read | warning | plan | Cross-file | Defer (needs real-repo precision evidence) |
| 19 | `untangle/unreferenced` | Definition that nothing references | warning | plan | Cross-file | Drop (owned by `vulture`) |
| 20 | `untangle/unused-dependency` | Declared distribution that nothing uses | warning | plan | Cross-file, project metadata (out of scope) | Drop (owned by `deptry`) |
| 21 | `optimize/linear-scan-in-loop` | Membership test against a list, or a frame filter, inside a loop | warning | unsafe | Single-module | Defer (needs real-repo precision evidence) |
| 22 | `optimize/loop-invariant-call` | Call in a loop that reads nothing the loop changes | warning | unsafe, plan | Single-module | Defer (needs real-repo precision evidence) |
| 23 | `optimize/materialized-for-one` | Sort or collection that is read for one element | warning | unsafe, plan | Single-module | Drop (owned by Ruff) |
| 24 | `optimize/repeated-call` | Same call twice in a function with no write between | warning | unsafe, plan | Single-module | Defer (needs real-repo precision evidence) |
| 25 | `optimize/repeated-mask` | Same boolean mask twice in a function with no write between | warning | unsafe | Single-module | Port (pure) |
| 26 | `python/canonical-api` | External API that has a declared project replacement | warning | plan | Project config | Port (config -> #33) |
| 27 | `python/default-only-subclass` | Subclass that only sets defaults | warning | plan | Single-module | Defer (needs real-repo precision evidence) |
| 28 | `python/mock-return-echo` | Test that only asserts the `return_value` of its own mock | warning | plan | Single-module | Port (pure) |
| 29 | `python/staticmethod-namespace-class` | Class that only holds two or more static methods | warning | plan | Single-module | Defer (needs real-repo precision evidence) |
| 30 | `harden/disabled-test` | Skipped or exclusive test in JavaScript, Go or Rust | warning | unsafe | Out of scope | Drop (owned by Biome) |
| 31 | `harden/flaky-test-heuristic` | Unseeded randomness, clock read or rerun decorator in a test | hint | unsafe | Single-module | Defer (needs real-repo precision evidence) |
| 32 | `pandas/step-joins-existing-column` | Pipeline step that joins a column that an earlier step added | error | plan | Single-module | Port (pure) |
| 33 | `pandas/step-reads-later-column` | Pipeline step that reads a column that a later step joins | error | plan | Single-module | Port (pure) |

## Evidence and precision risk

"Sites" are hits of a throwaway Python prototype on 26 installed packages (see [Method](#method)). The prototype approximates each spec, so use the counts as orders of magnitude.

"None found" means that no tool listed under [Method](#method) reports the pattern.

### Port

| Rule | Tool overlap | Precision risk and required scope |
| --- | --- | --- |
| `pandas/step-reads-later-column` | None found. | **Low.** When every read and `join` always runs and the later `join` has no suffix argument, the pipeline always fails: the early read raises `KeyError`, or the `join` raises `ValueError` if the input already has the column. Runs of both marked fixtures raised `KeyError`, and a run with the column present raised `ValueError`. Count only reads, joins and step calls that always run. Skip those inside a branch, loop or `try`, such as `if "cost" in frame`. Skip a `join` with `suffixes`, `lsuffix`, `rsuffix`, extra positional arguments, `*args` or `**kwargs`, because it can succeed. Skip computed column names, and treat a rename, drop or unknown step as unknown columns. The summary covers functions of the same module only. |
| `pandas/step-joins-existing-column` | None found. | **Low.** Within the same scope, the finding is a certain `ValueError`: runs of both marked fixtures raised it. Apply the same exclusions. Share the step summary with the rule above. |
| `optimize/repeated-mask` | None found. | **Low** when both masks are in one straight-line block. The prototype found 48 such sites in 7 packages, and all are real repeats. **High** across branches: a mask in each arm of an `if` runs once. End the match at a write to any operand, at a write through another name for the same array, and at a call that can change it. Compare with `ComparableExpr`. |
| `python/mock-return-echo` | None found. Ruff `PGH005` reports mock assertions that are not called or do not exist, such as `m.assert_called`, which is a different defect. | **Low.** The shape is exact. It had 0 sites in 3,781 test-side modules, so expect few findings outside generated tests. |
| `python/canonical-api` | Partial. Ruff `TID251` resolves aliases such as `st.norm.ppf`, but it also reports the owning module. `per-file-ignores` can only turn off `TID251` as a whole for a file. | **Low.** The project declares the mapping, and the rule infers nothing. |
| `untangle/dotted-symbol-alias` | None found for a used alias. The shipped `python/symbol-alias` does not report `name = mod.attr`. | **Low** by definition, with a low yield: 13 sites in 4 packages. Some are deliberate, but the shipped `python/symbol-alias` applies the same policy inside one module. Ship a separate rule, so that `python/symbol-alias` does not depend on the resolver. |

### Drop

| Rule | Owner check | What the owner does not cover |
| --- | --- | --- |
| `untangle/unused-dependency` | `deptry` reports `DEP002` for an unused `httpx`, and for an unused extra. | Uses from config files and plugins. Exempt them with `per_rule_ignores`. |
| `untangle/unreferenced` | `vulture` reports `unused_helper` in `samples/untangle/main.py`. | Names used from YAML or shell files. List them in a whitelist. |
| `untangle/orphaned-module` | `jscpd --dead-code` reports `samples/untangle/orphan_util.py` as an unused file, and treats a `[project.scripts]` target as an entry point. | References from other config files. A module named only in `compose.yaml` is still reported. An imported module is also reported if no entry point reaches it. |
| `untangle/duplicate-definition` | `jscpd --similarity` and `jscpd --ignore-identifiers` both report a renamed copy of a 13-line function. | Domain rules, such as ignoring `np.asarray` wrappers. Short copies need lower limits, such as `--min-tokens 12 --min-lines 2`. |
| `untangle/package-cycle` | `acyclic_siblings` treats each child of a package as one node, as the spec does. It reports the spec's example, where one import is inside a method, and a cycle that needs a `TYPE_CHECKING` import. | It also reports cycles between flat modules, which the spec leaves to `import-cycle`. |
| `untangle/import-cycle` | `reportImportCycles` reports the cycle in `samples/untangle/cycle_a.py`, and cycles through `pkg/__init__.py`, a function-level import or a `TYPE_CHECKING` import. It names every file in the chain. | It is off by default. `import-linter` misses the `__init__.py` cycle, and Pylint `R0401` can report on an unrelated module. A check of import-time cycles only belongs in #35: by that measure, 9 of 12 packages tested have a cycle. |
| `untangle/bypassed-package-facade` | A `protected` contract reports the spec's example, `from pkg.curves.steps import Steps`. | It does not discover facades from `__all__`. Automatic discovery is the problem: it gave 8,651 sites in 15 packages. |
| `optimize/materialized-for-one` | `FURB192` (stable) reports `sorted(x)[0]`, which is the only golden marker, and `sorted(x)[-1]`. `RUF015` (stable) reports `list(x)[0]`. The shipped `pandas/sort-then-head` reports `sort_values(...)` with `.head(n)`, `.tail(n)`, `.iloc[0]` or `.iloc[-1]`, and `numpy/reduce-last` reports `np.cumsum(x)[-1]`. | `argsort()[0]`, `x.cumsum()[-1]`, `diff(...)[0]`, `.head()` or `.tail()` without a count, and some sort orders and keys, such as an explicit `ascending=True`, a descending `.tail(n)`, and `by=` or several columns with `.head(n)` or `.iloc[0]`. The spec also lists `arr.sort()[0]`, which raises `TypeError` in NumPy. The first two had 3 sites in 2 packages. |
| `untangle/intra-package-private-import` | `reportPrivateUsage` reports the spec's example at the import, `from pkg.capital import _check_limits`. Ruff `PLC2701` (preview) reports such imports only across packages. | Pyright is broader. It also reports `_private` names imported from a `_private` module, imports in `__init__.py` and tests, and private attribute access. It is off by default in the `basic` and `standard` modes. The pattern had 2,728 sites in 24 packages, so keep the check optional. `ban-imports` from #33 can express a narrower ban. |
| `harden/disabled-test` | The spec covers JavaScript, Go and Rust. Biome `noSkippedTests` reports the `test.skip` form of its fixture, `disabled.test.js`, and `noFocusedTests` reports `test.only`. The spec assigns Python to `python/test-skip`, which ships. | `test.todo`, and Go and Rust tests. `xpx` does not analyze these languages. |

### Defer

| Rule | Tool overlap | Why the evidence is not sufficient |
| --- | --- | --- |
| `untangle/colliding-export` | None found. | House style. 926 names collide in 22 packages, and an import path already separates them. |
| `untangle/default-argument` | Partial, for single functions. Ruff `UP015` reports `open("x", mode="r")`, `UP012` reports `"x".encode(encoding="utf-8")`, and the shipped `arch/reindex-is-default` reports `reindex=False`. | It contradicts shipped rules. `pandas/pivot-table-default-mean` asks for a named aggregation such as `aggfunc="mean"`, which is the default that this rule removes. The declared `safe` fix is also wrong for a library whose default changes, as `linearmodels/kernel-default-bandwidth` documents. |
| `untangle/dual-surface-forwarder` | Partial. In a module without `__all__`, the shipped `python/pass-through-function` reports a function whose single `return` builds a class and passes its parameters to one method. It skips functions listed in `__all__`. | 63 sites in 10 packages, mostly deliberate pairs such as `scipy.signal.lti.bode` and `bode`, or `django.core.signing.dumps`. |
| `untangle/inline-exported-expression` | None found. | It needs a custom algebraic normalizer and name-similarity heuristics. The corpus has no golden marker to test them. |
| `untangle/inline-project-helper` | None found. | It needs a Boolean normalizer and a data-flow model for validators. The corpus has no golden marker. |
| `untangle/private-import-reexport` | Partial. The `import-linter` contract `private_modules` reports private modules imported from outside their parent package. Ruff `PLC2701` reports private names from another package. | 276 sites in 5 of 12 packages, of which `private_modules` would report 18. The prototype did not apply the spec's exclusions for import cycles and intentional internal imports, so the precision is unknown. |
| `untangle/reexport-compat-module` | Partial. The shipped `python/import-alias` and Ruff `PLC0414` report `from pkg.dal import x as x`. Neither recognizes a whole module that only re-exports. | 71 sites in 13 packages. They include deliberate API modules such as `pandas/tseries/api.py`, and deprecation shims that must stay until a major release. |
| `untangle/single-use-helper` | None found. | 1,861 sites in 26 packages. A named step is often clearer than inline code. |
| `untangle/single-use-module` | None found. | 1,822 sites in 26 packages. One importer is normal for a module behind a facade. |
| `untangle/single-use-wrapper` | None found. The shipped `python/pass-through-function` reports pure forwards. | Not measured separately. It has the same weakness as `single-use-helper`: a call count says nothing about clarity. |
| `untangle/unread-init-param` | Partial. `vulture` reports `self._tol = tol`, but misses `self.dead = dead`, because the read of the parameter counts as a use of the same name. Ruff `ARG002` sees the parameter as used. | 22 sites in 10 packages, of which at least 4 are false: `django` sets `allow_reuse_address`, which a standard library base class reads, and 3 others assign to a property. `rich` stores `locals_hide_dunder` and never reads it from `self`, which is a true finding. Types from #12 can exclude attributes that a base class declares or a property backs. Public attributes that only library users read stay a risk. |
| `optimize/linear-scan-in-loop` | Partial. Ruff `PLR6201` (preview) reports list literals, including the golden marker on `optimize/patterns.py:63`. The shipped `numpy/mask-per-label` and `pandas/lookup-per-row` report some frame filters. No tool reports the marker on line 25, where the list comes from `list(lookup)`, or a frame filter in a plain `for` loop of a module that imports only pandas. | One uncovered part was measured: a local list used only for membership. It had 16 sites in 9 packages, and source code alone does not show whether those lists are long enough to matter. A port of that part alone fails the golden gate, which requires the list literal too. |
| `optimize/loop-invariant-call` | Partial. `perflint` `W8201` reports the pattern, but its last release is from 2024-01-10. Ruff has no equivalent. | Purity is not provable in general. The prototype found 5,344 calls of unknown purity and 883 with an allowlisted name. The golden markers require reports on an unknown `compute(base)`. |
| `optimize/repeated-call` | None found. | The same purity problem: 12,483 unknown calls and 3,583 with an allowlisted name, such as `len(x)`. The golden markers require reports on an unknown `compute(value)`. |
| `python/default-only-subclass` | Partial. Pylint `W0246` reports an `__init__` that forwards its parameters unchanged. It ignores fixed arguments and class attributes. | 715 sites in 21 packages. Class attributes are the extension interface of frameworks, for example `django` migrations and `sqlalchemy` types. |
| `python/staticmethod-namespace-class` | None found. | 9 sites in 5 packages, none clearly useful. Most implement an interface by inheritance. A port must require a class without bases. |
| `harden/flaky-test-heuristic` | Partial. The shipped `python/test-rerun` reports reruns. Ruff `NPY002` and the shipped `numpy/legacy-random` report global NumPy draws. Ruff `S311` reports standard library draws such as `random.random()`, for a security reason. Shipped rules such as `sklearn/missing-random-state` and `arch/arch-unseeded-draws` report missing seeds for their libraries. `DTZ005` reports naive `datetime.now()`. The shipped `numpy/rng-in-loop` reports an unseeded `default_rng()` in a loop. None found for one outside a loop. | 1,806 global draws, 275 unseeded generators and 36 clock reads in tests. The spec cannot tell a flaky test from one that holds for any input. |

#### Bar for deferred rules

Port a deferred rule only if all of these conditions hold:

1. It runs on at least three application repositories as well as libraries. The sample here contains libraries only.
2. A person reviews at least 30 sites, or all sites if there are fewer, and accepts at least 90% as worth changing.
3. No maintained tool has started to cover it. Repeat the check with the current versions.

Phases 1 to 3 do not need this bar. Their findings are certain failures, exact patterns or project configuration.

`optimize/linear-scan-in-loop`, `optimize/loop-invariant-call` and `optimize/repeated-call` need one more decision. A narrower version has a better chance, but it fails the current golden markers.

## Constraints for the ports

- **Golden coverage.** Only 8 of the 33 rules have a positive `# xpd:` marker: the 5 `optimize` rules, the 2 `pandas` rules and `untangle/default-argument`. Ports of the other rules need their own fixtures and an entry in `RULES_WITHOUT_POSITIVE_MARKERS`. Do not edit the corpus samples.
- **Pack gate.** `optimize/patterns.py` imports nothing, so the `optimize` pack must always be active, like `python`.
- **Partial scans.** A rule that claims "nothing reads this" is wrong when `xpx` receives only changed files, as in a pre-commit hook. A later port of `untangle/unread-init-param` must run only on a whole-project scan.
- **No second import resolver.** Collect import statements in the existing AST pass and resolve them with `ty_module_resolver`.
- **Do not adopt `ruff_graph` for #35.** Version `0.0.25` is published, but it parses each file again, returns file paths without import locations, always includes function-level imports, and depends on `ruff_linter`.

## Method

1. Read all 33 specs in `extra/behavioral/` and the fixtures in `samples/{equiv,graph,harden,optimize,pandas,pipeline,python,untangle}`.
2. Built small projects from the examples in the specs and ran each tool on them and on the fixtures.
3. Ran the marked `pandas` pipelines to confirm the exceptions.
4. Ran the prototype on 9,601 modules (5,820 production, 3,781 test-side) from 26 packages, including `scikit-learn`, `scipy`, `pandas`, `statsmodels`, `sympy`, `django` and `sqlalchemy`.

| Tool | Version | Release date |
| --- | --- | --- |
| Ruff | 0.17.8 | 2026-12-17 |
| `deptry` | 0.25.1 | 2026-03-18 |
| `import-linter` | 2.18 | 2026-12-17 |
| `vulture` | 2.16 | 2026-03-25 |
| `jscpd` | 5.5.0 | 2026-12-28 |
| Pylint | 4.2.1 | 2026-12-20 |
| Pyright | 1.1.414 | 2026-09-10 |

Biome was run only on a JavaScript test for `harden/disabled-test`. The shipped `xpx` rules were checked with a release build.

Limits: the prototype matches names instead of resolved symbols, and it does not cover `untangle/default-argument`, `untangle/inline-exported-expression`, `untangle/inline-project-helper`, `untangle/single-use-wrapper` or the two `pandas` rules.
