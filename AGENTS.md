# `xpx` Architecture & Rule-Porting Contract

`xpx` is a standalone, single-binary Rust Python analyzer built on Astral's pinned `0.0.25` crates (`ruff_python_parser`, `ruff_python_ast`, `ruff_python_semantic`, `ruff_python_index`, `ruff_python_trivia`, `ruff_python_importer`, `ruff_python_codegen`, `ruff_python_edits`, `ruff_diagnostics`, `ruff_annotate_snippets`, `ruff_source_file`, `ruff_text_size`).

Source specs and golden samples live in `/home/bsa/Code/curated-rules`.

## Hard invariants (no slop, no spaghetti)

1. **Single parse + 2-phase semantic/check pass per file.** `Checker::check_module` (`src/checker.rs`) checks non-relative imports first (`collect_imported_modules`), exits immediately if no enabled pack is active, then builds a complete `ruff_python_semantic::SemanticModel` (with deferred function/class/lambda bodies and `resolve_load`) and runs one AST `Visitor` walk. Never re-parse source inside a rule.
2. **Import-gated packs (`PackSet` bitmask).** Every library pack declares its `import_roots` in `Pack::meta()` (`src/registry.rs`). Pack handlers only execute when `checker.is_pack_active(Pack::...)` is true; inside each pack's `check_call`, dispatch by method/attribute name where possible and check `checker.is_rule_enabled(&RULE)` before constructing messages or fixes.
3. **One rule per file.** Put each rule in `src/rules/<pack>/<rule_snake_case>.rs` exporting `pub static RULE: RuleMeta` and a focused `pub fn check(...)`. Shared pack-only helpers (e.g. `is_arch_model_or_result`) live in `src/rules/<pack>/mod.rs`.
4. **Use Astral crates directly—no bespoke reimplementations.**
   - AST matching & keyword lookup: `ruff_python_ast` (`call.arguments.find_keyword(...)`, `call.arguments.find_argument_value(...)`, `checker.tokens()`).
   - Import/alias/scope/binding resolution: guard import-based matches with `checker.resolves_unambiguously_to_module(expr, "<root>")` alongside `checker.semantic()` (`matches_qualified_name`, `resolve_qualified_name`, `lookup_symbol`, `only_binding`, `resolve_name`, `resolve_builtin_symbol`, `match_typing_expr`, `current_scope`, `current_statement`, `current_expression_parent`).
   - Variable origin lookup: `checker.all_assignments_match(expr, pred)` (backed directly by `SemanticModel` `BindingId` + `Scope::get_all`) and `checker.has_non_assign_binding_in_module(name)`.
   - Loop context: `checker.in_loop()` (reset across `def`/`class`/`lambda`; excludes comprehension's outermost iterable; includes `while` conditions).
   - Edits & fixes: `ruff_diagnostics::{Edit, Fix}` (`Fix::safe_edit`, `Fix::unsafe_edit`), `src/edits.rs` (`remove_keyword_argument` using `checker.tokens()`), `ruff_python_importer::Insertion`, `ruff_python_codegen::Generator`. Never scan raw source strings for commas/delimiters.
   - Diagnostics rendering: `ruff_annotate_snippets` (already wired in `src/diagnostic.rs`).
5. **Size & complexity ceilings.** `clippy.toml` caps functions at 120 lines, cognitive complexity at 25, arguments at 6, and bool parameters at 1. `unsafe` is forbidden, `clippy::all` is denied, and `clippy::pedantic` plus the guardrail lints in `Cargo.toml` must pass under `-D warnings`.

## Rust craft & review rules

- **Application-crate posture:** Treat `xpx` as an application crate, not a published library—concrete types, `anyhow::Result`, undocumented internal `pub` items, pack helpers in `src/rules/<pack>/mod.rs`, and mandatory `=0.0.25` Astral pins are intentional. Avoid speculative traits, generics, or builders (the typed tier’s TypeProvider trait is the exception).
- **Ownership, panics, and determinism:** Never `.clone()` just to appease the borrow checker (prefer borrows, `std::mem::take`/`Option::take`, or splitting expressions); accept `&str`/`&[T]` over `&String`/`&Vec<T>`. Never `.unwrap()` outside tests; use pattern matching / `let ... else` / `?` instead of check-then-unwrap, and in non-test code state the violated invariant in every `expect()`/`assert!()` message (do not rewrite existing test assertions). Never let `HashMap`/`FxHashSet` iteration order leak into diagnostics, edits, or output. Avoid per-item `format!` allocations in loops (`writeln!` into buffers).
- **No lint dodging:** Never weaken `[lints]` or add `#[expect(...)]` to get a rule past size or complexity ceilings—split the function or extract a pack helper. Any genuinely justified suppression must use `#[expect(clippy::..., reason = "...")]` on the narrowest item (the CLI binary's stderr expectation in `src/main.rs` is intentional).
- For version-bounded variants, use `RULE.since(...)` or `RULE.bounded(since, until)` with an independent `.replacement(&[...])` floor for gated edits. Pass the variant to `checker.report*` or `checker.emit_variant(diagnostic, variant)` for evidence-backed diagnostics.
- **Behavioral rule porting:**
  1. Port the rule spec's observable behavior (positive/negative cases, span, fix applicability), not its Tree-sitter/`ast-grep` matcher structure.
  2. If a spec or golden sample looks ambiguous or quirky, preserve its tested behavior and flag it in a note—never edit samples or `# xpd:` markers to pass.
  3. Keep each rule proportionate; extract repeated AST/origin logic into `src/rules/<pack>/mod.rs` or `Checker` instead of duplicating it, and add no helper that no rule uses yet.
- **Pack/batch audit order:** When reviewing a finished pack or batch, check in priority order—(1) correctness, reachable panics on untrusted ASTs, and nondeterminism; (2) error handling and fix safety; (3) idiom and clarity—citing `file:line`, grouping repeats, and showing minimal fixes while respecting the application-crate rules above.

## Procedure to port a rule from `/home/bsa/Code/curated-rules`

1. Read `/home/bsa/Code/curated-rules/pure/<pack>/<rule>.json` (and `_pack.json` for pack import roots/helpers) plus the referenced sample files in `/home/bsa/Code/curated-rules/samples/<pack>/`.
2. If `<pack>` is new:
   - Add its variant + `PackMeta` in `src/registry.rs`.
   - Create `src/rules/<pack>/mod.rs` and wire it in `src/rules/mod.rs`.
3. Create `src/rules/<pack>/<rule_snake_case>.rs` with `pub static RULE: RuleMeta` (`id: "<pack>/<rule>"`, `name: "<rule>"`) and `pub fn check(...)`.
4. Register `&<rule_snake_case>::RULE` in the pack’s `RULES` slice (included in `ALL_RULES` by `src/registry.rs`) and dispatch it from `src/rules/<pack>/mod.rs`.
5. While iterating on a rule, run focused pack/rule tests and `tests/golden.rs`; run the full pure verification gate before committing or moving to a separate task:
   ```bash
   XPX_REQUIRE_GOLDEN=1 cargo fmt --check && cargo clippy --all-targets -- -D warnings && XPX_REQUIRE_GOLDEN=1 cargo test --lib --bins --tests
   ```
   `tests/golden.rs` validates every rule available in the current build against all `# xpd: <rule>` markers in its pack's golden sample files (zero false negatives, zero false positives, ≥1 positive hit per rule unless listed in `RULES_WITHOUT_POSITIVE_MARKERS`, `fix_safety` matches emitted `Fix::applicability()` — use `FixSafety::Mixed` for rules with both safe and unsafe variants, and `Checker::report_full` for per-variant severity overrides) and verifies both `Safe` and `Unsafe` autofixes parse cleanly (with `Safe` fixes clearing diagnostics).

## Porting a typed rule

1. Read the spec in `/home/bsa/Code/curated-rules/extra/fact_gated/<pack>/`, its pack metadata and the referenced samples. Check the positive markers and nearby negatives. Use a pure rule if the match only needs Ruff’s AST and bindings.
2. Keep the module and its `RuleMeta` available in both builds. Put `&<rule>::RULE` in the pack’s `TYPED_RULES` slice and include the slice once in `PACK_TYPED_RULES` in `src/registry.rs`. This supplies `requires_types()`, selectors and `RuleSet::type_packs()`. Remove any deferred entry for the rule. Keep typed imports, helpers, checks and dispatch behind `#[cfg(feature = "typed")]`. Pure builds must compile without `ruff_db`, Salsa or ty.
3. Dispatch from the pack’s `check_typed_call` or the appropriate existing visitor hook. Wire new typed hooks in `src/rules/mod.rs` with the active typed pack guard. Check the method name and `checker.is_rule_enabled(&RULE)` before querying `checker.facts()`. Reuse its `TyTypeProvider`, indexed module and shared domain helpers. Fail closed on unknown or ambiguous evidence. Never parse a second tree or build a database inside a rule.
4. Create an owned report with `checker.diagnostic(&RULE, range, message)`. Add `Evidence::new(range, Fact::Type(evidence))` or the relevant domain fact to `diagnostic.evidence`. Preserve uncertainty, set any variant severity and eligible fix, then call `checker.emit(diagnostic)`. Same-file ranges use the checked source, including concatenated notebook cells. For cross-file evidence, use `.with_origin(origin)` with coordinates captured at inference time and cell-relative notebook ranges. For pure `fact_gated` rules pass `Evidence::note` to `checker.report_fact` with the AST range that established the fact. Describe only what the match proves. Other pure reports default to empty evidence.
5. Exercise the rule in the hermetic golden harness and focused tests, including shadowed imports, uncertain inputs, fixes and negative cases. Use `build_ty_rayon_pool` with `ruff_db::STACK_SIZE` for typed work, including stdin and historical checks. Passing zero workers honors `RAYON_NUM_THREADS`. Keep notebook edits in the cell-safe pipeline in `src/notebook.rs`. Use the historical filesystem for all Git revision imports.
6. While iterating on a typed rule, run focused tests and typed `golden`; run the pure gate above and the full typed gate once before committing or pushing.

   ```bash
   export XPX_REQUIRE_GOLDEN=1
   cargo fmt --all -- --check
   cargo clippy --all-targets --all-features -- -D warnings
   cargo nextest run --lib --bins --tests --bench ty_phase0 --all-features
   cargo test --doc --all-features
   ```

Typed builds require unwinding for Salsa cancellation. Only pure release and wheel builds may set `CARGO_PROFILE_RELEASE_PANIC=abort`. Keep the stripped pure Linux binary at or below 12,582,912 bytes.

## Local compute & multi-agent build hygiene

- **Avoid duplicate Rust gates:** Iterate on focused rule/pack tests while developing, and run the full pure and typed gates once per finished revision. Run `cargo nextest run --lib --bins --tests` (plus `--bench ty_phase0` for typed) or `cargo test --lib --bins --tests` so Criterion benchmarks are not executed in debug mode; keep `cargo clippy --all-targets` so benchmarks stay compile- and lint-checked. After passing identical Rust gates, run non-Rust pre-commit checks with `SKIP=cargo-fmt,cargo-clippy,cargo-test uvx prek run --all-files`. Preflight `command -v cargo-nextest` before starting a long gate (install a prebuilt binary from GitHub releases or via `cargo binstall cargo-nextest`, or fall back to `cargo test --lib --bins --tests --all-features`).
- **Fast local binaries:** Use `--profile fast-release --bin xpx` or `--profile fast-release --features typed --bin xpx-typed` for local smoke runs and probes. Always pass `--bin` on typed builds so Cargo does not link both `xpx` and `xpx-typed`. Reserve `--release` (fat LTO) for the 12 MiB pure binary-size gate and final release benchmarks.
- **Review & council reuse:** Read-only reviewers should reuse passing CI results and uploaded artifacts for the exact revision rather than rebuilding full suites or fat-LTO binaries in throwaway `CARGO_TARGET_DIR`s, and remove scratch target directories when done.
- **Shared-host concurrency:** Disk write pressure (`/proc/pressure/io`) bottlenecks parallel Rust builds before CPU saturation. Budget `CARGO_BUILD_JOBS` per host (not per agent), coordinate heavy typed/release builds when I/O or memory PSI is elevated, and set `RAYON_NUM_THREADS`, `RUST_TEST_THREADS`, or nextest `--test-threads` independently when needed.
