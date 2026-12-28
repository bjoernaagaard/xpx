# Roadmap for the `extra/behavioral` rules

Issue: [#13](https://github.com/bjoernaagaard/xpx/issues/13). Evaluated on 2026-12-28 against `xpx` at `064f21b`.

Port 9 of the 33 rules. Drop 9 that a maintained tool or a shipped `xpx` rule already owns. Defer 15 until a measurement on real repositories shows an acceptable precision.

## Summary

### Verdicts by pack

| Pack | Rules | Port (pure) | Port (config -> #33) | Port (graph/typed -> #34/#35) | Drop | Defer |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `untangle` | 20 | 0 | 0 | 3 | 7 | 10 |
| `optimize` | 5 | 2 | 0 | 0 | 1 | 2 |
| `python` | 4 | 1 | 1 | 0 | 0 | 2 |
| `harden` | 2 | 0 | 0 | 0 | 1 | 1 |
| `pandas` | 2 | 2 | 0 | 0 | 0 | 0 |
| **Total** | **33** | **5** | **1** | **3** | **9** | **15** |

### Recommended phases

| Phase | Rules | Depends on | Exit condition |
| --- | --- | --- | --- |
| 1. Pure | `pandas/step-reads-later-column`, `pandas/step-joins-existing-column`, `optimize/repeated-mask`, `python/mock-return-echo`, `optimize/linear-scan-in-loop` | Nothing. `Checker` has the required semantics. | Golden gate passes. `python/mock-return-echo` also needs its own fixture, because the corpus has no marker for it. |
| 2. Config | `python/canonical-api` | #33 | `[tool.xpx.canonical-apis]` exempts the owning module and tests per entry. |
| 3. Import graph | `untangle/import-cycle`, `untangle/dotted-symbol-alias` | #35, and the module resolver from #12 | Cycle check is opt-in and reports the full import chain. |
| 4. Typed | `untangle/unread-init-param` | #12, then the evidence output of #34 | Properties, unresolved bases and partial scans produce no finding. |
| 5. Measure again | The 15 deferred rules | Phases 1 to 4 | Each rule meets the [bar for deferred rules](#bar-for-deferred-rules), or is closed as not planned. |

### Rules not to port

| Rule | Owner | Use instead |
| --- | --- | --- |
| `untangle/unused-dependency` | `deptry` | `DEP002` |
| `untangle/unreferenced` | `vulture` | Default run, with a whitelist for dynamic uses |
| `untangle/orphaned-module` | `jscpd` | `jscpd --dead-code`, "Unused files" |
| `untangle/duplicate-definition` | `jscpd` | `jscpd --similarity`, or `--ignore-identifiers` for renamed copies |
| `untangle/package-cycle` | `import-linter` | `acyclic_siblings` contract |
| `untangle/bypassed-package-facade` | `import-linter` | `protected` contract for each facade |
| `optimize/materialized-for-one` | Ruff | `FURB192` and `RUF015`, plus the shipped `pandas/sort-then-head` |
| `untangle/intra-package-private-import` | `xpx` | Shipped `python/module-private-name`, plus Ruff `PLC2701` (preview) across packages |
| `harden/disabled-test` | `xpx` | Shipped `python/test-skip` |

If #35 later ships its own contract engine, sibling cycles and facade protection belong there as contract kinds. They do not need separate rules.

## Classification of all 33 rules

Every spec has exactly one variant. The Fix column gives the spec metadata:

- `safe` or `unsafe` is the declared `fix_safety`.
- `plan` means that the spec only describes a refactoring plan for `xpd check --plan`. `xpx` has no such command, so a port reports without a fix.

The Dependency column uses these labels:

- **Single-module**: AST and semantic model of one file (`ruff_python_semantic`, `Checker`).
- **Project config**: a table in `pyproject.toml` or `xpx.toml` (#33).
- **Cross-file**: import graph, module resolution or types (`ty_module_resolver`, `ruff_db`, `ruff_graph`).
- **Out of scope**: not Python analysis, or a whole-project job outside a linter.

| # | Rule | Reports | Severity | Fix | Dependency | Verdict |
| ---: | --- | --- | --- | --- | --- | --- |
| 1 | `untangle/bypassed-package-facade` | Import that reaches past a package whose `__init__.py` has a static `__all__` | warning | unsafe, plan | Cross-file | Drop (owned by `import-linter`) |
| 2 | `untangle/colliding-export` | Same public top-level name in two or more modules | info | plan | Cross-file | Defer (needs real-repo precision evidence) |
| 3 | `untangle/default-argument` | Literal keyword argument equal to the callee's default | warning | safe | Cross-file | Defer (needs real-repo precision evidence) |
| 4 | `untangle/dotted-symbol-alias` | Module-level `name = mod.attr` where `mod` is a project module | warning | plan | Cross-file | Port (graph/typed -> #35) |
| 5 | `untangle/dual-surface-forwarder` | Exported method or function that only forwards to another export of the module | warning | plan | Single-module | Defer (needs real-repo precision evidence) |
| 6 | `untangle/duplicate-definition` | Functions or classes that share 80% or more of their normalized code | warning | plan | Cross-file | Drop (owned by `jscpd`) |
| 7 | `untangle/import-cycle` | Strongly connected modules in the import graph | warning | unsafe | Cross-file | Port (graph/typed -> #35) |
| 8 | `untangle/inline-exported-expression` | Expression that repeats the formula of an exported function | warning | unsafe, plan | Cross-file | Defer (needs real-repo precision evidence) |
| 9 | `untangle/inline-project-helper` | Condition that repeats a project predicate or a configured validator | warning | unsafe, plan | Cross-file, and Project config for validators | Defer (needs real-repo precision evidence) |
| 10 | `untangle/intra-package-private-import` | `_private` symbol imported from a public sibling module | warning | plan | Cross-file (package layout) | Drop (owned by `xpx`) |
| 11 | `untangle/orphaned-module` | Production module that nothing imports | hint | plan | Cross-file | Drop (owned by `jscpd`) |
| 12 | `untangle/package-cycle` | Sibling packages that import each other, in any scope | warning | plan | Cross-file | Drop (owned by `import-linter`) |
| 13 | `untangle/private-import-reexport` | Private import that has a proven public re-export | warning | plan | Cross-file | Defer (needs real-repo precision evidence) |
| 14 | `untangle/reexport-compat-module` | Module that only re-exports other project modules | warning | plan | Cross-file | Defer (needs real-repo precision evidence) |
| 15 | `untangle/single-use-helper` | Only call of a short unexported helper | warning | plan | Cross-file | Defer (needs real-repo precision evidence) |
| 16 | `untangle/single-use-module` | Module with one production importer | hint | unsafe | Cross-file | Defer (needs real-repo precision evidence) |
| 17 | `untangle/single-use-wrapper` | Thin wrapper with one call site | hint | unsafe | Cross-file | Defer (needs real-repo precision evidence) |
| 18 | `untangle/unread-init-param` | `__init__` parameter stored on `self` and never read | warning | plan | Cross-file | Port (graph/typed -> #34) |
| 19 | `untangle/unreferenced` | Definition that nothing references | warning | plan | Cross-file | Drop (owned by `vulture`) |
| 20 | `untangle/unused-dependency` | Declared distribution that nothing uses | warning | plan | Out of scope | Drop (owned by `deptry`) |
| 21 | `optimize/linear-scan-in-loop` | Membership test against a list, or a frame filter, inside a loop | warning | unsafe | Single-module | Port (pure) |
| 22 | `optimize/loop-invariant-call` | Call in a loop that reads nothing the loop changes | warning | unsafe | Single-module | Defer (needs real-repo precision evidence) |
| 23 | `optimize/materialized-for-one` | Sort or collection that is read for one element | warning | unsafe | Single-module | Drop (owned by Ruff) |
| 24 | `optimize/repeated-call` | Same call twice in a function with no write between | warning | unsafe | Single-module | Defer (needs real-repo precision evidence) |
| 25 | `optimize/repeated-mask` | Same boolean mask twice in a function with no write between | warning | unsafe | Single-module | Port (pure) |
| 26 | `python/canonical-api` | External API that has a declared project replacement | warning | plan | Project config | Port (config -> #33) |
| 27 | `python/default-only-subclass` | Subclass that only sets defaults | warning | plan | Single-module | Defer (needs real-repo precision evidence) |
| 28 | `python/mock-return-echo` | Test that only asserts the `return_value` of its own mock | warning | plan | Single-module | Port (pure) |
| 29 | `python/staticmethod-namespace-class` | Class that only holds two or more static methods | warning | plan | Single-module | Defer (needs real-repo precision evidence) |
| 30 | `harden/disabled-test` | Skipped or exclusive test in JavaScript, Go or Rust | warning | unsafe | Out of scope | Drop (owned by `xpx`) |
| 31 | `harden/flaky-test-heuristic` | Unseeded randomness, clock read or rerun decorator in a test | hint | unsafe | Single-module | Defer (needs real-repo precision evidence) |
| 32 | `pandas/step-joins-existing-column` | Pipeline step that joins a column that an earlier step added | error | plan | Single-module | Port (pure) |
| 33 | `pandas/step-reads-later-column` | Pipeline step that reads a column that a later step joins | error | plan | Single-module | Port (pure) |

## Evidence and precision risk

"Sites" are hits of a throwaway Python prototype on 26 installed packages (see [Method](#method)). The prototype approximates each spec, so use the counts as orders of magnitude.

"None found" means that no Ruff `0.17.8` rule and none of `deptry`, `import-linter`, `vulture` and `jscpd` reports the pattern.

### Port

| Rule | Tool overlap | Precision risk and required scope |
| --- | --- | --- |
| `pandas/step-reads-later-column` | None found. | **Low.** The finding is a proven `KeyError`: both marked fixtures raise it when run. Skip computed column names, and treat a rename, drop or unknown step as unknown columns. The summary covers functions of the same module only. |
| `pandas/step-joins-existing-column` | None found. | **Low.** The finding is a proven `ValueError`: both marked fixtures raise it when run. Skip a `join` with `lsuffix` or `rsuffix`. Share the step summary with the rule above. |
| `optimize/repeated-mask` | None found. | **Low** when both masks are in one straight-line block. The prototype found 48 such sites in 7 packages, and all are real repeats. **High** across branches: a mask in each arm of an `if` runs once. Compare with `ComparableExpr`. |
| `python/mock-return-echo` | None found. Ruff `PGH005` reports misspelled mock assertions, a different defect. | **Low.** The shape is exact. It had 0 sites in 3,781 test-side modules, so expect few findings outside generated tests. |
| `optimize/linear-scan-in-loop` | Partial. Ruff `PLR6201` (preview) reports list literals, including the golden marker on `optimize/patterns.py:63`. It misses the marker on line 25, where the list comes from `list(lookup)`. The shipped `pandas/lookup-per-row` reports frame filters inside a per-row lambda. | **Medium.** Report a local name bound once to `list(...)`, `sorted(...)` or a list comprehension only when the function uses it for membership alone. That scope had 16 sites in 9 packages. Use `hint` severity and no automatic fix, because set elements must be hashable. |
| `python/canonical-api` | Partial. Ruff `TID251` resolves aliases such as `st.norm.ppf`, but it also reports the owning module. `per-file-ignores` can only turn off `TID251` as a whole for a file. | **Low.** The project declares the mapping, and the rule infers nothing. |
| `untangle/import-cycle` | Partial. The `import-linter` contract `acyclic_siblings` reports cycles between siblings, but keeps a cycle between `pkg/__init__.py` and `pkg/a.py`. Pylint `R0401` finds that cycle, but reports it on line 1 of an unrelated module. | **High if on by default.** All 12 packages tested have at least one cycle in the graph from `ruff analyze graph`. The largest covers 279 of the 583 `networkx` files. Make the check opt-in, count only imports that run at import time, and build it on `ruff_graph`, which is published at `0.0.25`. |
| `untangle/dotted-symbol-alias` | None found for a used alias. The shipped `python/symbol-alias` covers `name = other_name` only. | **Low** by definition, with a low yield: 13 sites in 4 packages, some of them deliberate. Extend `python/symbol-alias` when the resolver can prove that `mod` is a project module. |
| `untangle/unread-init-param` | Partial. `vulture` reports `self._tol = tol`, but misses `self.dead = dead`, because the read of the parameter counts as a use of the same name. Ruff `ARG002` sees the parameter as used. | **Medium.** The prototype found 22 sites in 10 packages. At least 4 are false: `django` sets `allow_reuse_address`, which the standard library base class reads, and 3 others assign to a property. `rich` stores `locals_hide_dunder` and never reads it from `self`, which is a true finding. Types resolve both false cases. Public attributes that only library users read stay a risk. |

### Drop

| Rule | Owner check | What the owner does not cover |
| --- | --- | --- |
| `untangle/unused-dependency` | `deptry` reports `DEP002` for an unused `httpx`, and for an unused extra. | Uses from config files and plugins. Exempt them with `per_rule_ignores`. |
| `untangle/unreferenced` | `vulture` reports `unused_helper` in `samples/untangle/main.py`. | Names used from YAML or shell files. List them in a whitelist. |
| `untangle/orphaned-module` | `jscpd --dead-code` reports `samples/untangle/orphan_util.py` as an unused file, and treats a `[project.scripts]` target as an entry point. | References from other config files were not tested. |
| `untangle/duplicate-definition` | `jscpd --similarity` and `jscpd --ignore-identifiers` both report a renamed copy of a 13-line function. | Domain rules, such as ignoring `np.asarray` wrappers. |
| `untangle/package-cycle` | `acyclic_siblings` treats each child of a package as one node, as the spec does. It reports the spec's example, where one import is inside a method, and a cycle that needs a `TYPE_CHECKING` import. | Nothing relevant. |
| `untangle/bypassed-package-facade` | A `protected` contract reports the spec's example, `from pkg.curves.steps import Steps`. | It does not discover facades from `__all__`. Automatic discovery is the problem: it gave 8,651 sites in 15 packages. |
| `optimize/materialized-for-one` | `FURB192` (stable) reports `sorted(x)[0]`, which is the only golden marker, and `sorted(x)[-1]`. `RUF015` (stable) reports `list(x)[0]`. The shipped `pandas/sort-then-head` reports `sort_values(...)` with `.head(n)`, `.tail(n)` or `.iloc[0]`. | `argsort()[0]` and `cumsum()[-1]`, with 3 sites in 2 packages. Propose a NumPy rule if demand appears. |
| `untangle/intra-package-private-import` | The shipped `python/module-private-name` reports the `_check_limits` definition itself and gives the same advice. Ruff `PLC2701` skips imports within one package and reports them across packages. | The import line. It had 2,728 sites in 24 packages, so the convention is normal. A project that wants the ban can use `ban-imports` from #33. |
| `harden/disabled-test` | The spec covers JavaScript, Go and Rust, and assigns Python to `python/test-skip`, which ships. Its fixture is `disabled.test.js`. | Other languages, which `xpx` does not analyze. |

### Defer

| Rule | Tool overlap | Why the evidence is not sufficient |
| --- | --- | --- |
| `untangle/colliding-export` | None found. | House style. 926 names collide in 22 packages, and an import path already separates them. |
| `untangle/default-argument` | None found. | It contradicts shipped rules. `pandas/pivot-table-default-mean` asks for an explicit `aggfunc="mean"`, which is the default that this rule removes. The declared `safe` fix is also wrong for a library whose default changes, as `linearmodels/kernel-default-bandwidth` documents. |
| `untangle/dual-surface-forwarder` | None found. The shipped `python/pass-through-function` leaves exported functions alone. | 63 sites in 10 packages, mostly deliberate pairs such as `scipy.signal.lti.bode` and `bode`, or `django.core.signing.dumps`. |
| `untangle/inline-exported-expression` | None found. | It needs a custom algebraic normalizer and name-similarity heuristics. The corpus has no golden marker to test them. |
| `untangle/inline-project-helper` | None found. | It needs a Boolean normalizer and a data-flow model for validators. The corpus has no golden marker. |
| `untangle/private-import-reexport` | Partial. The `import-linter` contract `private_modules` reports private modules imported from outside their parent package. Ruff `PLC2701` reports private names from another package. | 276 sites in 5 of 12 packages, of which `private_modules` would report 18. Most of the rest are imports inside one package, where a move to the public path can close an import cycle. |
| `untangle/reexport-compat-module` | None found. | 71 sites in 13 packages. They include deliberate API modules such as `pandas/tseries/api.py`, and deprecation shims that must stay until a major release. |
| `untangle/single-use-helper` | None found. | 1,861 sites in 26 packages. A named step is often clearer than inline code. |
| `untangle/single-use-module` | None found. | 1,822 sites in 26 packages. One importer is normal for a module behind a facade. |
| `untangle/single-use-wrapper` | None found. The shipped `python/pass-through-function` reports pure forwards. | Not measured separately. It has the same weakness as `single-use-helper`: a call count says nothing about clarity. |
| `optimize/loop-invariant-call` | Partial. `perflint` `W8201` reports the pattern, but its last release is from 2024-01-10. Ruff has no equivalent. | Purity is not provable in general. The prototype found 5,344 calls of unknown purity and 883 with an allowlisted name. The golden markers require reports on an unknown `compute(base)`. |
| `optimize/repeated-call` | None found. | The same purity problem: 12,483 unknown calls and 3,583 with an allowlisted name, such as `len(x)`. The golden markers require reports on an unknown `compute(value)`. |
| `python/default-only-subclass` | None found. | 715 sites in 21 packages. Class attributes are the extension interface of frameworks, for example `django` migrations and `sqlalchemy` types. |
| `python/staticmethod-namespace-class` | None found. | 9 sites in 5 packages, none clearly useful. Most implement an interface by inheritance. A port must require a class without bases. |
| `harden/flaky-test-heuristic` | Partial. The shipped `python/test-rerun` reports reruns. Ruff `NPY002` and the shipped `numpy/legacy-random` report global NumPy draws. `DTZ005` reports naive `datetime.now()`. No tool above reports an unseeded `default_rng()`. | 1,806 global draws, 275 unseeded generators and 36 clock reads in tests. The spec cannot tell a flaky test from one that holds for any input. |

#### Bar for deferred rules

Port a deferred rule only if all of these conditions hold:

1. It runs on at least three application repositories as well as libraries. The sample here contains libraries only.
2. A person reviews at least 30 sites, or all sites if there are fewer, and accepts at least 90% as worth changing.
3. No maintained tool has started to cover it. Repeat the check with the current versions.

`optimize/loop-invariant-call` and `optimize/repeated-call` need one more decision. A version limited to provably pure calls has a better chance, but it fails the current golden markers.

## Constraints for the ports

- **Golden coverage.** Only 8 of the 33 rules have a positive `# xpd:` marker: the 5 `optimize` rules, the 2 `pandas` rules and `untangle/default-argument`. Ports of the other rules need their own fixtures and an entry in `RULES_WITHOUT_POSITIVE_MARKERS`. Do not edit the corpus samples.
- **Pack gate.** `optimize/patterns.py` imports nothing, so the `optimize` pack must always be active, like `python`.
- **Partial scans.** A rule that claims "nothing reads this" is wrong when `xpx` receives only changed files, as in a pre-commit hook. `untangle/unread-init-param` must run only on a whole-project scan.
- **No standalone graph code.** Use `ruff_graph` and `ty_module_resolver`. Do not write a second import resolver.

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

Limits: the prototype matches names instead of resolved symbols, and it does not cover `untangle/default-argument`, `untangle/inline-exported-expression`, `untangle/inline-project-helper`, `untangle/single-use-wrapper` or the two `pandas` rules.
