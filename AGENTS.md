# `xpx` Architecture & Rule-Porting Contract

`xpx` is a standalone, single-binary Rust Python analyzer built on Astral's pinned `0.0.25` crates (`ruff_python_parser`, `ruff_python_ast`, `ruff_python_semantic`, `ruff_python_index`, `ruff_python_trivia`, `ruff_python_importer`, `ruff_python_codegen`, `ruff_python_edits`, `ruff_diagnostics`, `ruff_annotate_snippets`, `ruff_source_file`, `ruff_text_size`, `ruff_notebook`).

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
5. **Size, complexity, and build-footprint ceilings.** `clippy.toml` caps functions at 120 lines, cognitive complexity at 25, arguments at 6, and bool parameters at 1. `unsafe` is forbidden, `clippy::all` is denied, and `clippy::pedantic` plus the guardrail lints in `Cargo.toml` must pass under `-D warnings`. Keep integration tests consolidated under `tests/it/` (CI enforces `<= 2` top-level `tests/*.rs` binaries) and keep the stripped Linux release binary (`CARGO_PROFILE_RELEASE_PANIC=abort`) at or below `12,582,912` bytes. Do not add bespoke type checkers, in-memory Git VFS layers, or custom policy DSLs.

## Rust craft & review rules

- **Application-crate posture:** Treat `xpx` as an application crate, not a published library—concrete types, `anyhow::Result`, undocumented internal `pub` items, pack helpers in `src/rules/<pack>/mod.rs`, and mandatory `=0.0.25` Astral pins are intentional. Avoid speculative traits, generics, or builders.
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
5. Run the verification gate before moving to the next rule:
   ```bash
   XPX_REQUIRE_GOLDEN=1 cargo fmt --all -- --check && cargo clippy --all-targets -- -D warnings && XPX_REQUIRE_GOLDEN=1 cargo test
   ```
   `tests/it/golden.rs` validates every registered rule against all `# xpd: <rule>` markers in its pack's golden sample files (zero false negatives, zero false positives, ≥1 positive hit per rule unless listed in `RULES_WITHOUT_POSITIVE_MARKERS`, `fix_safety` matches emitted `Fix::applicability()` — use `FixSafety::Mixed` for rules with both safe and unsafe variants, and `Checker::report_full` for per-variant severity overrides) and verifies both `Safe` and `Unsafe` autofixes parse cleanly (with `Safe` fixes clearing diagnostics).
