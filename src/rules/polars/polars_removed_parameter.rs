use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/polars-removed-parameter",
    name: "polars-removed-parameter",
    pack: Pack::Polars,
    severity: Severity::Error,
    fix_safety: FixSafety::Mixed,
    summary: "Migrate parameters removed in Polars 2.0.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::RULE;
    use crate::checker::Checker;
    use crate::edits::{ImportTarget, remove_keyword_argument, resolve_import};
    use crate::rules::arch::{has_keyword_unpacking, last_identifier};
    use crate::rules::polars::typed::{
        FRAME, has_trivia, instances, member_evidence, member_name, migration_fix, targets_since,
    };
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::{ExceptHandler, Expr, ExprCall, Keyword, Stmt, helpers::any_over_expr};
    use ruff_text_size::Ranged;

    enum Change {
        Rename(&'static str),
        Boolean(&'static str, &'static str, &'static str),
        Rechunk,
        Ordering,
        Ddof,
        Retries,
        CompatLevel,
        Optimization,
        RemovedOptimization,
    }

    impl Change {
        fn advice(&self) -> String {
            match self {
                Self::Rename(new) => format!("Pass {new} instead."),
                Self::Boolean(new, yes, no) => {
                    format!("Pass {new}={yes} for True or {new}={no} for False.")
                }
                Self::Rechunk => {
                    "Call rechunk on the resulting DataFrame if you need contiguous chunks.".into()
                }
                Self::Ordering => "Omit ordering because categorical sorting is lexical.".into(),
                Self::Ddof => "Omit ddof because it did not affect the result.".into(),
                Self::Retries => "For object storage, set max_retries in storage_options.".into(),
                Self::CompatLevel => "Pass a CompatLevel through compat_level.".into(),
                Self::RemovedOptimization => {
                    "Remove the flag; it has no direct replacement.".into()
                }
                Self::Optimization => {
                    "Pass optimizations=pl.QueryOptFlags(...) to configure query optimization."
                        .into()
                }
            }
        }

        fn fix(
            &self,
            checker: &Checker<'_>,
            call: &ExprCall,
            kw: &Keyword,
            api: &str,
        ) -> Option<Fix> {
            let args = &call.arguments;
            let remove = || remove_keyword_argument(args, kw, checker.tokens(), checker.source());
            match self {
                Self::Rename(new) => {
                    let edit = if args.find_keyword(new).is_some() {
                        remove()?
                    } else {
                        Edit::range_replacement((*new).into(), kw.arg.as_ref()?.range())
                    };
                    Some(Fix::unsafe_edit(edit))
                }
                Self::Boolean(new, yes, no) => {
                    let Expr::BooleanLiteral(b) = &kw.value else {
                        return None;
                    };
                    let value = if b.value { yes } else { no };
                    if args.find_keyword(new).is_some()
                        || checker.indexer().comment_ranges().intersects(kw.range())
                        || (value.starts_with('"') && !checker.can_insert_quoted_string())
                    {
                        return None;
                    }
                    Some(Fix::unsafe_edit(Edit::range_replacement(
                        format!("{new}={value}"),
                        kw.range(),
                    )))
                }
                Self::Ordering
                    if matches!(&kw.value, Expr::StringLiteral(s) if s.value.to_str() == "lexical")
                        && !has_trivia(checker, args)
                        && !has_keyword_unpacking(args)
                        && args.args.is_empty() =>
                {
                    Some(migration_fix(checker, remove()?))
                }
                Self::Rechunk
                    if api.starts_with("read_")
                        && matches!(&kw.value, Expr::BooleanLiteral(b) if b.value) =>
                {
                    Some(Fix::unsafe_edits(
                        remove()?,
                        [Edit::insertion(".rechunk()".into(), call.end())],
                    ))
                }
                Self::Ordering | Self::Ddof | Self::Rechunk => Some(Fix::unsafe_edit(remove()?)),
                Self::CompatLevel | Self::Optimization => module_fix(checker, call, kw),
                Self::Retries | Self::RemovedOptimization => None,
            }
        }
    }

    fn optimization(key: &str) -> Option<Change> {
        match key {
            "no_optimization"
            | "predicate_pushdown"
            | "projection_pushdown"
            | "simplify_expression"
            | "slice_pushdown"
            | "comm_subplan_elim"
            | "comm_subexpr_elim"
            | "cluster_with_columns" => Some(Change::Optimization),
            "type_coercion" | "collapse_joins" | "_eager" | "_type_check" | "_check_order" => {
                Some(Change::RemovedOptimization)
            }
            _ => None,
        }
    }

    fn module_fix(checker: &Checker<'_>, call: &ExprCall, kw: &Keyword) -> Option<Fix> {
        let args = &call.arguments;
        let key = kw.arg.as_deref()?;
        let (module, import) = resolve_import(
            checker,
            ImportTarget::Module {
                module: "polars",
                alias: "pl",
            },
            kw.start(),
        )?;
        let replacement = if key == "future" {
            let Expr::BooleanLiteral(b) = &kw.value else {
                return None;
            };
            if args.find_keyword("compat_level").is_some() {
                return None;
            }
            let level = if b.value { "newest" } else { "oldest" };
            format!("compat_level={module}.CompatLevel.{level}()")
        } else {
            if args.find_keyword("optimizations").is_some()
                || args.keywords.iter().any(|other| {
                    other.range() != kw.range()
                        && other.arg.as_deref().and_then(optimization).is_some()
                })
            {
                return None;
            }
            if key == "no_optimization" {
                if !matches!(&kw.value, Expr::BooleanLiteral(b) if b.value) {
                    return None;
                }
                format!("optimizations={module}.QueryOptFlags.none()")
            } else {
                format!(
                    "optimizations={module}.QueryOptFlags({})",
                    checker.slice(kw)
                )
            }
        };
        if checker.indexer().comment_ranges().intersects(kw.range()) {
            return None;
        }
        Some(
            Fix::unsafe_edits(
                Edit::range_replacement(replacement, kw.range()),
                import.edit,
            )
            .isolate(import.isolation),
        )
    }

    fn parameter(api: &str, key: &str) -> Option<Change> {
        Some(match (api, key) {
            ("read_csv" | "scan_csv", "dtypes") => Change::Rename("schema_overrides"),
            ("read_csv" | "scan_csv", "missing_utf8_is_empty_string") => {
                Change::Boolean("empty_string_is_null", "False", "True")
            }
            ("read_parquet" | "scan_parquet", "allow_missing_columns") => {
                Change::Boolean("missing_columns", r#""insert""#, r#""raise""#)
            }
            (
                "read_csv" | "read_parquet" | "read_ipc" | "read_ndjson" | "scan_csv"
                | "scan_parquet" | "scan_ipc" | "scan_ndjson" | "read_ipc_stream",
                "rechunk",
            ) => Change::Rechunk,
            ("join", "join_nulls") => Change::Rename("nulls_equal"),
            ("pivot", "columns") => Change::Rename("on"),
            ("top_k" | "bottom_k", "descending") => Change::Rename("reverse"),
            ("rolling" | "group_by_dynamic" | "upsample", "by") => Change::Rename("group_by"),
            (
                "collect" | "collect_async" | "explain" | "show_graph" | "collect_all"
                | "collect_all_async",
                "streaming",
            ) => Change::Boolean("engine", r#""streaming""#, r#""in-memory""#),
            ("explain", "tree_format") => Change::Boolean("format", r#""tree""#, r#""plain""#),
            (
                "sink_csv" | "sink_ipc" | "sink_ndjson" | "sink_parquet" | "write_csv"
                | "write_ipc" | "write_parquet",
                "retries",
            ) => Change::Retries,
            ("Categorical", "ordering") => Change::Ordering,
            ("Array", "width") => Change::Rename("shape"),
            ("corr", "ddof") => Change::Ddof,
            ("glimpse", "return_as_string") => {
                Change::Boolean("return_type", r#""string""#, "None")
            }
            ("to_arrow" | "write_ipc" | "write_ipc_stream", "future") => Change::CompatLevel,
            ("collect" | "explain" | "show_graph" | "collect_all", key) => {
                return optimization(key);
            }
            _ => return None,
        })
    }

    fn method_receivers(api: &str) -> Option<&'static [&'static str]> {
        match api {
            "join" | "top_k" | "bottom_k" | "rolling" | "group_by_dynamic" | "upsample" => {
                Some(FRAME)
            }
            "pivot" | "write_csv" | "write_ipc" | "write_parquet" | "glimpse" | "to_arrow"
            | "write_ipc_stream" => Some(&["DataFrame"]),
            "collect" | "collect_async" | "explain" | "show_graph" | "sink_csv" | "sink_ipc"
            | "sink_ndjson" | "sink_parquet" => Some(&["LazyFrame"]),
            "shift" => Some(&["DataFrame", "LazyFrame", "Series", "Expr"]),
            _ => None,
        }
    }

    fn compatibility_guard(checker: &Checker<'_>) -> bool {
        let test = |expr: &Expr| {
            any_over_expr(expr, |e| {
                matches!(last_identifier(e), Some("hasattr" | "__version__"))
            })
        };
        checker
            .semantic()
            .current_statements()
            .any(|stmt| match stmt {
                Stmt::If(branch) => {
                    test(&branch.test)
                        || branch.elif_else_clauses.iter().any(|clause| {
                            clause.start() <= checker.semantic().current_statement().start()
                                && clause.test.as_ref().is_some_and(test)
                        })
                }
                Stmt::Try(block) => block.handlers.iter().any(|handler| {
                    let ExceptHandler::ExceptHandler(handler) = handler;
                    handler.type_.as_deref().is_some_and(|caught| {
                        any_over_expr(caught, |e| {
                            matches!(
                                last_identifier(e),
                                Some("AttributeError" | "TypeError" | "ImportError")
                            )
                        })
                    })
                }),
                _ => false,
            })
    }

    pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
        let func = &*call.func;
        let method = func
            .as_attribute_expr()
            .and_then(|attr| method_receivers(&attr.attr).map(|allowed| (attr, allowed)));
        let api = if let Some((attr, _)) = method {
            attr.attr.as_str()
        } else {
            if call.arguments.keywords.is_empty() {
                return;
            }
            let Some(name) = member_name(checker, func) else {
                return;
            };
            if method_receivers(name).is_some() {
                return;
            }
            name
        };
        if !targets_since(checker, &[2, 0]) {
            return;
        }
        if api == "shift" {
            if call
                .arguments
                .find_argument_value("n", 0)
                .is_some_and(Expr::is_none_literal_expr)
                && !compatibility_guard(checker)
                && let Some((attr, allowed)) = method
                && let Some(evidence) = instances(checker, &attr.value, allowed)
            {
                let mut diagnostic = checker.diagnostic(
                    &RULE,
                    call.range(),
                    "Polars shift no longer accepts None for n. Pass an integer number of periods.",
                );
                diagnostic.evidence = evidence;
                checker.emit_variant(diagnostic, RULE.since("2.0"));
            }
            return;
        }
        for kw in &call.arguments.keywords {
            let Some(key) = kw.arg.as_deref() else {
                continue;
            };
            let Some(change) = parameter(api, key) else {
                continue;
            };
            if compatibility_guard(checker) {
                return;
            }
            let evidence = if let Some((attr, allowed)) = method {
                instances(checker, &attr.value, allowed)
            } else {
                member_evidence(checker, func, api)
            };
            let Some(evidence) = evidence else { return };
            let range = match change {
                Change::Ordering | Change::Rechunk | Change::Ddof | Change::Retries => call.range(),
                _ => kw.range(),
            };
            let mut diagnostic = checker.diagnostic(
                &RULE,
                range,
                format!("Polars 2.0 removed {key} from {api}. {}", change.advice()),
            );
            diagnostic.evidence = evidence;
            diagnostic.fix = change.fix(checker, call, kw, api);
            checker.emit_variant(diagnostic, RULE.since("2.0").replacement(&[2, 0]));
        }
    }
}
