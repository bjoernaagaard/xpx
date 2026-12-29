use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "polars/removed-in-polars",
    name: "removed-in-polars",
    pack: Pack::Polars,
    severity: Severity::Error,
    fix_safety: FixSafety::Mixed,
    summary: "Replace APIs and configuration removed in Polars 2.0.",
};

#[cfg(feature = "typed")]
pub use typed::{check, check_putenv, check_stmt};

#[cfg(feature = "typed")]
mod typed {
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::{
        ExceptHandler, Expr, ExprAttribute, ExprCall, ExprContext, Operator, PythonVersion, Stmt,
        StringFlags, helpers::any_over_expr,
    };
    use ruff_python_semantic::{BindingKind, Imported};
    use ruff_source_file::LineRanges;
    use ruff_text_size::{Ranged, TextRange};

    use super::{RULE, Severity};
    use crate::checker::Checker;
    use crate::diagnostic::{Diagnostic, Evidence, Fact};
    use crate::edits::{ImportTarget, in_debug_field, in_f_string, resolve_import};
    use crate::rules::arch::last_identifier;
    use crate::rules::polars::is_polars;
    use crate::types::{ProbeId, TypeEvidence, TypeProvider};

    fn guarded(checker: &Checker<'_>, candidate: TextRange) -> bool {
        checker
            .semantic()
            .current_statements()
            .any(|stmt| match stmt {
                Stmt::If(branch) => {
                    let compatibility_test = |test: &Expr| {
                        any_over_expr(test, |e| {
                            matches!(last_identifier(e), Some("hasattr" | "__version__"))
                        })
                    };
                    compatibility_test(&branch.test)
                        || branch.elif_else_clauses.iter().any(|clause| {
                            clause.start() <= candidate.start()
                                && clause.test.as_ref().is_some_and(compatibility_test)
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

    fn affects_project(checker: &Checker<'_>) -> bool {
        (checker.config().targets.get("polars").is_some()
            || checker.targets_since("polars", &[2, 0]))
            && checker
                .facts()
                .is_some_and(|facts| !facts.provider().is_shadowed("polars"))
    }

    fn emit(
        checker: &mut Checker<'_>,
        diagnostic: Diagnostic,
        replacement: Option<&'static [u64]>,
    ) {
        checker.emit_variant(
            diagnostic,
            RULE.since("2.0.dev0").optional_replacement(replacement),
        );
    }

    fn receiver_type(
        checker: &Checker<'_>,
        receiver: &Expr,
        probe: ProbeId,
    ) -> Option<TypeEvidence> {
        let evidence = checker.facts()?.provider().matches_probe(receiver, probe);
        evidence.matched.then_some(evidence)
    }

    fn add_receiver_evidence(
        checker: &Checker<'_>,
        diagnostic: &mut Diagnostic,
        receiver: &Expr,
        ty: TypeEvidence,
    ) {
        diagnostic
            .evidence
            .push(Evidence::new(receiver.range(), Fact::Type(ty)));
        if let Expr::Attribute(attr) = receiver
            && let Some(facts) = checker.facts()
            && let Some(origin) = facts.provider().workspace_symbol(attr)
        {
            diagnostic.evidence.push(origin);
        }
    }

    // One visit covers both a bound reference and its optional call. A call whose
    // arguments cannot be migrated falls back to the attribute-only diagnostic.
    pub fn check<'a>(checker: &mut Checker<'a>, expr: &'a Expr) {
        match expr {
            Expr::BinOp(bin) if bin.op == Operator::BitOr => {
                if affects_project(checker)
                    && !guarded(checker, bin.range())
                    && let Some(left) = receiver_type(checker, &bin.left, ProbeId::PolarsEnum)
                    && let Some(right) = receiver_type(checker, &bin.right, ProbeId::PolarsEnum)
                    && let Some(facts) = checker.facts()
                    && !facts.provider().has_foreign_operator(bin, "polars")
                {
                    let mut diagnostic = checker.diagnostic(&RULE, bin.range(), "Polars 2.1.0 raises TypeError for the union operator on two Enum dtypes. Construct an Enum from the combined categories.");
                    add_receiver_evidence(checker, &mut diagnostic, &bin.left, left);
                    add_receiver_evidence(checker, &mut diagnostic, &bin.right, right);
                    emit(checker, diagnostic, None);
                }
            }
            Expr::Attribute(attr) if attr.ctx == ExprContext::Load => match attr.attr.as_str() {
                "groups" | "read_csv_batched" | "threadpool_size" | "set_auto_structify" => {
                    check_member(checker, expr, attr.attr.as_str());
                }
                "count" if attr.value.is_name_expr() => check_member(checker, expr, "count"),
                _ => check_method(checker, attr),
            },
            Expr::Name(name) if name.ctx == ExprContext::Load => {
                let semantic = checker.semantic();
                if let Some(binding) = semantic.resolve_name(name)
                    && let BindingKind::FromImport(import) = &semantic.binding(binding).kind
                    && let [
                        "polars",
                        member @ ("count" | "groups" | "read_csv_batched" | "threadpool_size"),
                    ] = import.qualified_name().segments()
                {
                    check_member(checker, expr, member);
                }
            }
            _ => {}
        }
    }

    fn called<'a>(checker: &Checker<'a>, range: TextRange) -> Option<&'a ExprCall> {
        checker
            .semantic()
            .current_expression_parent()?
            .as_call_expr()
            .filter(|call| call.func.range() == range)
    }

    fn check_member<'a>(checker: &mut Checker<'a>, expr: &'a Expr, member: &str) {
        let call = called(checker, expr.range()).filter(|call| call.arguments.is_empty());
        let (range, message) = match member {
            "count" => {
                let Some(call) = call else { return };
                (
                    call.range(),
                    "Polars 2.1.0 raises TypeError for count with zero arguments. Use len to count all rows.",
                )
            }
            "groups" => (
                expr.range(),
                "Polars 2.1.0 raises AttributeRemovedError for groups. Add a row index and aggregate the index per group.",
            ),
            "read_csv_batched" => (
                expr.range(),
                "Polars 2.1.0 raises AttributeRemovedError for read_csv_batched. Use scan_csv followed by collect_batches.",
            ),
            "threadpool_size" => (
                expr.range(),
                "Polars 2.1.0 raises AttributeRemovedError for threadpool_size. Use thread_pool_size.",
            ),
            "set_auto_structify" => (
                expr.range(),
                "Polars 2.1.0 raises AttributeRemovedError for set_auto_structify. Wrap multiple outputs with pl.struct.",
            ),
            _ => return,
        };
        let Some(facts) = checker.facts() else { return };
        if !checker.resolves_unambiguously_to_module(expr, "polars")
            || !affects_project(checker)
            || guarded(checker, range)
        {
            return;
        }
        let mut diagnostic = checker.diagnostic(&RULE, range, message);
        if let Expr::Attribute(attr) = expr {
            let (base, path) = if member == "set_auto_structify" {
                let Expr::Attribute(config) = &*attr.value else {
                    return;
                };
                (&*config.value, "Config.set_auto_structify")
            } else {
                (&*attr.value, member)
            };
            let provider = facts.provider();
            if !checker.semantic().matches_qualified_name(base, &["polars"])
                || provider.library_member(expr, "polars").as_deref() != Some(path)
            {
                return;
            }
            let module = TypeEvidence::matched_with(Vec::new(), provider.display_type(base), None);
            diagnostic
                .evidence
                .push(Evidence::new(base.range(), Fact::Type(module)));
            diagnostic.fix = match member {
                "threadpool_size" if call.is_some() => {
                    Some(rename(checker, attr, "thread_pool_size"))
                }
                "threadpool_size" => Some(Fix::unsafe_edit(replace(attr, "thread_pool_size"))),
                // The old expression's default output name was "count", not "len".
                "count" => Some(Fix::unsafe_edit(replace(attr, "len"))),
                _ => None,
            };
        } else {
            // Removed imports do not have a type in modern Polars. Cite the
            // actual import binding rather than inventing a function type.
            let Some(name) = expr.as_name_expr() else {
                return;
            };
            let Some(id) = checker.semantic().resolve_name(name) else {
                return;
            };
            diagnostic.evidence.push(Evidence::new(
                checker.semantic().binding(id).range(),
                Fact::Note(format!("Imported polars.{member}")),
            ));
        }
        emit(
            checker,
            diagnostic,
            (member == "threadpool_size").then_some(&[0, 20, 7]),
        );
    }

    fn method_target(attr: &ExprAttribute) -> Option<(&Expr, ProbeId, &'static str)> {
        use ProbeId::{
            PolarsArray, PolarsDataFrame, PolarsElement, PolarsEnum, PolarsExpr, PolarsFrame,
            PolarsLazyFrame,
        };
        let value = &*attr.value;
        Some(match attr.attr.as_str() {
            "melt" => (
                value,
                PolarsFrame,
                "Polars 2.1.0 raises AttributeRemovedError for melt. Use unpivot with index and on.",
            ),
            "with_row_count" => (
                value,
                PolarsFrame,
                "Polars 2.1.0 raises AttributeRemovedError for with_row_count. Use with_row_index and supply name=\"row_nr\" to keep the old default name.",
            ),
            "approx_n_unique" => (
                value,
                PolarsFrame,
                "Polars 2.1.0 raises AttributeRemovedError for approx_n_unique. Select an approx_n_unique expression for each column.",
            ),
            "fetch" => (
                value,
                PolarsLazyFrame,
                "Polars 2.1.0 raises AttributeRemovedError for fetch. Use head and collect to limit the output.",
            ),
            "profile" => (
                value,
                PolarsLazyFrame,
                "Polars 2.1.0 raises AttributeRemovedError for profile. Use explain to inspect the plan and time collect separately.",
            ),
            "with_context" => (
                value,
                PolarsLazyFrame,
                "Polars 2.1.0 raises AttributeRemovedError for with_context. Use horizontal concat and check that the inputs have equal heights.",
            ),
            "__dataframe__" => (
                value,
                PolarsDataFrame,
                "Polars 2.1.0 raises AttributeRemovedError for __dataframe__. Use to_arrow or to_pandas for interchange.",
            ),
            "agg_groups" => (
                value,
                PolarsExpr,
                "Polars 2.1.0 raises AttributeRemovedError for agg_groups. Add a row index and aggregate that column per group.",
            ),
            "flatten" => (
                value,
                PolarsExpr,
                "Polars 2.1.0 raises AttributeRemovedError for flatten. Use list.explode and choose how to handle null and empty lists.",
            ),
            "rechunk" => (
                value,
                PolarsExpr,
                "Polars 2.1.0 raises AttributeRemovedError for rechunk. Call rechunk on the collected DataFrame.",
            ),
            "where" => (
                value,
                PolarsExpr,
                "Polars 2.1.0 raises AttributeRemovedError for where. Use filter on the expression.",
            ),
            "shrink_dtype" => (
                value,
                PolarsExpr,
                "Polars 2.1.0 raises AttributeRemovedError for shrink_dtype. Call shrink_dtype on a Series after collecting.",
            ),
            "register_plugin" => (
                value,
                PolarsExpr,
                "Polars 2.1.0 raises AttributeRemovedError for register_plugin. Use polars.plugins.register_plugin_function.",
            ),
            "width" => (
                value,
                PolarsArray,
                "Polars 2.1.0 raises AttributeRemovedError for width. Read size on the array dtype.",
            ),
            "union" => (
                value,
                PolarsEnum,
                "Polars 2.1.0 raises AttributeRemovedError for union. Construct an Enum from the combined category lists and keep each label once.",
            ),
            "count" => {
                let grouping = grouping_method(value)?;
                (
                    &*grouping.value,
                    PolarsFrame,
                    "Polars 2.1.0 raises AttributeRemovedError for GroupBy.count. Use len and name the output count if you need the old column name.",
                )
            }
            method => {
                let namespace = value.as_attribute_expr()?;
                let message = namespace_message(namespace.attr.as_str(), method)?;
                (&*namespace.value, PolarsElement, message)
            }
        })
    }

    fn check_method<'a>(checker: &mut Checker<'a>, attr: &'a ExprAttribute) {
        let Some((receiver, probe, message)) = method_target(attr) else {
            return;
        };
        let value = &*attr.value;
        if !affects_project(checker) || guarded(checker, attr.range()) {
            return;
        }
        let Some(ty) = receiver_type(checker, receiver, probe) else {
            return;
        };
        let Some(facts) = checker.facts() else { return };
        let foreign = |member| facts.provider().has_foreign_member(member, "polars");
        if foreign(attr)
            || (receiver.range() != value.range()
                && value
                    .as_attribute_expr()
                    .or_else(|| grouping_method(value))
                    .is_some_and(foreign))
        {
            return;
        }
        // Eager rolling and dynamic groups only support aggregation, not len.
        let (range, fix, message) = if attr.attr.as_str() == "count"
            && grouping_method(value).is_some_and(|grouping| grouping.attr.as_str() != "group_by")
            && receiver_type(checker, receiver, ProbeId::PolarsLazyFrame).is_none()
        {
            let range = called(checker, attr.range())
                .filter(|call| call.arguments.is_empty())
                .map_or_else(|| attr.range(), Ranged::range);
            (
                range,
                None,
                "Polars removed GroupBy.count. Aggregate pl.len().alias(\"count\") to count rows in each window.",
            )
        } else {
            let (range, fix) = method_fix(checker, attr, &ty);
            (range, fix, message)
        };
        let mut diagnostic = checker.diagnostic(&RULE, range, message);
        add_receiver_evidence(checker, &mut diagnostic, receiver, ty);
        diagnostic.fix = fix;
        emit(
            checker,
            diagnostic,
            (attr.attr.as_str() == "width").then_some(&[0, 20, 31]),
        );
    }

    fn grouping_method(group: &Expr) -> Option<&ExprAttribute> {
        let method = group.as_call_expr()?.func.as_attribute_expr()?;
        matches!(
            method.attr.as_str(),
            "group_by" | "group_by_dynamic" | "rolling"
        )
        .then_some(method)
    }

    fn namespace_message(namespace: &str, method: &str) -> Option<&'static str> {
        Some(match (namespace, method) {
            ("dt", "datetime") => {
                "Polars 2.1.0 raises AttributeRemovedError for datetime. Use dt.replace_time_zone(None)."
            }
            ("dt", "with_time_unit") => {
                "Polars 2.1.0 raises AttributeRemovedError for with_time_unit. Cast to Int64 and then to a Datetime with the desired unit."
            }
            ("str", "explode") => {
                "Polars 2.1.0 raises AttributeError for explode. Use str.split(\"\").explode() and check how empty strings are handled."
            }
            ("cat", "get_categories") => {
                "Polars 2.1.0 raises AttributeRemovedError for get_categories. Use unique for observed labels or dtype.categories for the full Enum."
            }
            ("cat", "is_local") => {
                "Polars 2.1.0 raises AttributeRemovedError for is_local. Polars now shares categorical mappings by category identity."
            }
            ("cat", "to_local") => {
                "Polars 2.1.0 raises AttributeRemovedError for to_local. Use explicit Categories when you need separate category identities."
            }
            ("cat", "uses_lexical_ordering") => {
                "Polars 2.1.0 raises AttributeRemovedError for uses_lexical_ordering. Categorical ordering is lexical."
            }
            _ => return None,
        })
    }

    fn replace(attr: &ExprAttribute, name: &str) -> Edit {
        Edit::range_replacement(name.into(), attr.attr.range())
    }

    fn rename(checker: &Checker<'_>, attr: &ExprAttribute, to: &str) -> Fix {
        let edit = replace(attr, to);
        // Debug f-strings, templates and postponed annotations expose source text.
        if checker.semantic().in_annotation()
            || in_debug_field(checker, attr.range())
            || checker
                .facts()
                .is_none_or(|facts| facts.has_polars_rename_conflict(to))
        {
            return Fix::unsafe_edit(edit);
        }
        Fix::safe_edit(edit)
    }

    fn can_insert_quotes(checker: &Checker<'_>) -> bool {
        checker
            .config()
            .python_version()
            .is_some_and(PythonVersion::supports_pep_701)
            || !in_f_string(checker)
    }

    fn method_fix<'a>(
        checker: &Checker<'a>,
        attr: &'a ExprAttribute,
        ty: &TypeEvidence,
    ) -> (TextRange, Option<Fix>) {
        let method = attr.attr.as_str();
        let fallback = (attr.range(), None);
        if method == "where" {
            return (
                attr.range(),
                Some(Fix::unsafe_edit(replace(attr, "filter"))),
            );
        }
        if method == "width" {
            // An annotation alone permits a subclass to override width.
            let array = |e: &Expr| {
                matches!(e, Expr::Call(call)
                if is_polars(checker, &call.func, "Array"))
            };
            let fix = if matches!(ty.matched_fqns.as_slice(), [name] if name.matches("polars.datatypes.classes", "Array"))
                && (array(&attr.value) || checker.all_assignments_match(&attr.value, array))
            {
                rename(checker, attr, "size")
            } else {
                Fix::unsafe_edit(replace(attr, "size"))
            };
            return (attr.range(), Some(fix));
        }
        let Some(call) = called(checker, attr.range()) else {
            return fallback;
        };
        let args = &call.arguments;
        let fix = match method {
            "melt" => {
                let Some(fix) = melt_fix(checker, attr, call) else {
                    return fallback;
                };
                Some(fix)
            }
            "fetch" if args.len() == 1 && args.find_positional(0).is_some() => {
                Some(Fix::unsafe_edits(
                    replace(attr, "head"),
                    [Edit::insertion(".collect()".into(), call.end())],
                ))
            }
            "with_row_count"
                if args.find_keyword("name").is_some()
                    || args.args.iter().any(|arg| !arg.is_starred_expr()) =>
            {
                Some(Fix::unsafe_edit(replace(attr, "with_row_index")))
            }
            _ if !args.is_empty() => return fallback,
            "approx_n_unique" => approx_unique_fix(checker, attr, call),
            "datetime" => Some(Fix::unsafe_edits(
                replace(attr, "replace_time_zone"),
                [Edit::insertion("None".into(), args.inner_range().start())],
            )),
            "with_row_count" | "count" | "explode" => can_insert_quotes(checker).then(|| {
                let (name, argument) = match method {
                    "with_row_count" => ("with_row_index", "name=\"row_nr\""),
                    "count" => ("len", "name=\"count\""),
                    _ => ("split", "\"\""),
                };
                let insert = Edit::insertion(argument.into(), args.inner_range().start());
                let suffix =
                    (method == "explode").then(|| Edit::insertion(".explode()".into(), call.end()));
                Fix::unsafe_edits(replace(attr, name), std::iter::once(insert).chain(suffix))
            }),
            _ => return fallback,
        };
        (call.range(), fix)
    }

    fn melt_fix(checker: &Checker<'_>, attr: &ExprAttribute, call: &ExprCall) -> Option<Fix> {
        let args = &call.arguments;
        let continuations = checker.indexer().continuation_line_starts();
        let first = checker.source().line_start(args.start());
        let last = checker.source().line_start(args.end());
        if !args.args.is_empty()
            || checker.indexer().comment_ranges().intersects(args.range())
            || continuations
                .get(continuations.partition_point(|&line| line < first))
                .is_some_and(|&line| line < last)
        {
            return None;
        }
        let mut edits = Vec::new();
        for keyword in &args.keywords {
            let key = keyword.arg.as_ref()?;
            let to = match key.as_str() {
                "id_vars" => "index",
                "value_vars" => "on",
                "variable_name" | "value_name" => continue,
                _ => return None,
            };
            edits.push(Edit::range_replacement(to.into(), key.range()));
        }
        Some(Fix::unsafe_edits(replace(attr, "unpivot"), edits))
    }

    fn approx_unique_fix(
        checker: &Checker<'_>,
        attr: &ExprAttribute,
        call: &ExprCall,
    ) -> Option<Fix> {
        let (module, import) = resolve_import(
            checker,
            ImportTarget::Module {
                module: "polars",
                alias: "pl",
            },
            attr.start(),
        )?;
        let expr = Edit::insertion(
            format!("{module}.all().approx_n_unique()"),
            call.arguments.inner_range().start(),
        );
        Some(
            Fix::unsafe_edits(
                replace(attr, "select"),
                std::iter::once(expr).chain(import.edit),
            )
            .isolate(import.isolation),
        )
    }

    pub fn check_stmt(checker: &mut Checker<'_>, stmt: &Stmt) {
        let (range, message) = match stmt {
            Stmt::Assign(assign) => {
                if let [Expr::Subscript(target)] = assign.targets.as_slice()
                    && matches!(&*target.value, Expr::Attribute(attr) if attr.attr.as_str() == "environ")
                {
                    check_environment(checker, &target.value, &target.slice, stmt.range());
                }
                return;
            }
            Stmt::Import(import) => {
                let Some(alias) = import
                    .names
                    .iter()
                    .find(|alias| interchange(alias.name.as_str()))
                else {
                    return;
                };
                (alias.name.range(), INTERCHANGE_MESSAGE)
            }
            Stmt::ImportFrom(import) if import.level == 0 => {
                let Some(module) = &import.module else { return };
                if interchange(module.as_str()) {
                    (module.range(), INTERCHANGE_MESSAGE)
                } else if module == "polars.interchange.protocol"
                    && let Some(alias) = import.names.iter().find(|alias| {
                        matches!(
                            alias.name.as_str(),
                            "DlpackDeviceType"
                                | "DtypeKind"
                                | "ColumnNullType"
                                | "ColumnBuffers"
                                | "CategoricalDescription"
                                | "Buffer"
                                | "Column"
                                | "DataFrame"
                                | "SupportsInterchange"
                                | "Endianness"
                                | "CopyNotAllowedError"
                        )
                    })
                {
                    (
                        alias.name.range(),
                        "Polars 2.1.0 raises ImportError for this interchange protocol name. Use the Arrow or pandas conversion APIs.",
                    )
                } else {
                    return;
                }
            }
            _ => return,
        };
        if affects_project(checker) && !guarded(checker, range) {
            let mut diagnostic = checker.diagnostic(&RULE, stmt.range(), message);
            diagnostic.evidence.push(Evidence::new(
                range,
                Fact::Note("Removed Polars interchange import".into()),
            ));
            emit(checker, diagnostic, None);
        }
    }

    const INTERCHANGE_MESSAGE: &str = "Polars 2.1.0 raises ModuleNotFoundError for this interchange submodule. Use the Arrow or pandas conversion APIs.";

    fn interchange(module: &str) -> bool {
        matches!(
            module,
            "polars.interchange.buffer"
                | "polars.interchange.column"
                | "polars.interchange.dataframe"
                | "polars.interchange.from_dataframe"
        )
    }

    pub fn check_putenv(checker: &mut Checker<'_>, call: &ExprCall) {
        if let [key, value] = call.arguments.args.as_ref()
            && !value.is_starred_expr()
            && call.arguments.keywords.is_empty()
        {
            check_environment(checker, &call.func, key, call.range());
        }
    }

    fn check_environment(checker: &mut Checker<'_>, target: &Expr, key: &Expr, range: TextRange) {
        let Expr::Attribute(attr) = target else {
            return;
        };
        let Expr::StringLiteral(literal) = key else {
            return;
        };
        let Some(string) = literal.as_single_part_string() else {
            return;
        };
        let (message, fix) = match checker.slice(string.content_range()) {
            "POLARS_AUTO_STRUCTIFY" => (
                "Polars 2.1.0 ignores POLARS_AUTO_STRUCTIFY. Wrap multiple outputs explicitly with pl.struct.",
                None,
            ),
            "POLARS_STREAMING_CHUNK_SIZE" => (
                "Polars 2.1.0 ignores POLARS_STREAMING_CHUNK_SIZE. Set POLARS_IDEAL_MORSEL_SIZE or call Config.set_streaming_chunk_size.",
                Some(Fix::unsafe_edit(Edit::range_replacement(
                    "POLARS_IDEAL_MORSEL_SIZE".into(),
                    string.content_range(),
                ))),
            ),
            _ => return,
        };
        if !string.flags.prefix().as_str().is_empty()
            || string.flags.is_triple_quoted()
            || !matches!(&*attr.value, Expr::Name(name) if name.id == "os")
            || !checker
                .semantic()
                .matches_qualified_name(&attr.value, &["os"])
            || !checker.resolves_unambiguously_to_module(target, "os")
            || !affects_project(checker)
        {
            return;
        }
        let mut diagnostic = checker.diagnostic(&RULE, range, message);
        diagnostic.severity = Severity::Warning;
        diagnostic.evidence.push(Evidence::new(
            key.range(),
            Fact::Note("Polars ignores this environment variable".into()),
        ));
        diagnostic.fix = fix;
        emit(checker, diagnostic, None);
    }
}
