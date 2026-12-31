use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::{Checker, expr_head_name};
use crate::edits::has_class_scope_name_collision;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{
    ambiguous_class_binding, has_keyword_unpacking, in_raises_context, int_value, keyword_value,
    lists_every_argument,
};

pub static RULE: RuleMeta = RuleMeta {
    id: "dask/apply-axis-0-unsupported",
    name: "apply-axis-0-unsupported",
    pack: Pack::Dask,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Dask DataFrame.apply only supports rows.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, receiver: &'a Expr) {
    // Extra positional arguments go to the function, not to the keyword-only axis.
    if has_keyword_unpacking(&call.arguments)
        || call.arguments.find_argument_value("function", 0).is_none()
        || keyword_value(call, "axis").is_some_and(|axis| {
            int_value(axis) != Some(0)
                && !matches!(axis, Expr::StringLiteral(s) if s.value.to_str() == "index")
        })
        || !direct_or_assigned(checker, receiver, |value| is_frame(checker, value))
        || in_raises_context(checker)
    {
        return;
    }
    checker.report(
        &RULE,
        call.range(),
        "Dask DataFrame.apply only supports rows. Use a column operation for columns, or axis=1 if you meant rows.",
    );
}

// Follow one assignment at each distinct step (projection, reader, pandas input),
// never an open-ended chain of aliases or calls.
fn direct_or_assigned<'a>(
    checker: &Checker<'a>,
    expr: &'a Expr,
    matches: impl Fn(&'a Expr) -> bool,
) -> bool {
    if expr.is_name_expr() {
        visible_head(checker, expr) && checker.all_assignments_match(expr, matches)
    } else {
        matches(expr)
    }
}

fn visible_head(checker: &Checker<'_>, expr: &Expr) -> bool {
    // Bound the work of repeated origin checks on heavily reassigned names.
    const MAX_BINDINGS: usize = 8;

    let Some(head) = expr_head_name(expr) else {
        return false;
    };
    let sem = checker.semantic();
    let Some(id) = sem.resolve_name(head) else {
        return false;
    };
    let scope = sem.binding(id).scope;
    !sem.scopes[scope].uses_star_imports()
        && !has_class_scope_name_collision(sem, &head.id)
        && !checker.is_shadowed_by_active_type_param(&head.id, Some(scope))
        && checker.eager_head_binding_scope(expr) == Some(scope)
        && sem.scopes[scope]
            .get_all(&head.id)
            .nth(MAX_BINDINGS)
            .is_none()
        && !ambiguous_class_binding(checker, expr)
}

fn is_frame<'a>(checker: &Checker<'a>, value: &'a Expr) -> bool {
    let base = if let Expr::Subscript(projection) = value {
        if !direct_or_assigned(checker, &projection.slice, |key| {
            is_column_list(checker, key) || is_frame_index(checker, key, &projection.value)
        }) {
            return false;
        }
        &*projection.value
    } else {
        value
    };
    direct_or_assigned(checker, base, |origin| is_frame_source(checker, origin))
}

fn is_frame_source<'a>(checker: &Checker<'a>, expr: &'a Expr) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    let Some(name) = checker.semantic().resolve_qualified_name(&call.func) else {
        return false;
    };
    let ["dask", "dataframe", reader] = name.segments() else {
        return false;
    };
    if !visible_head(checker, &call.func)
        || !checker.resolves_unambiguously_to_module(&call.func, "dask")
    {
        return false;
    }
    let args = &call.arguments;
    match *reader {
        "read_csv" => true,
        "read_json" => {
            // pandas' typ="series", custom engines and Series metadata can change the result.
            lists_every_argument(args)
                && keyword_value(call, "typ").is_none_or(
                    |typ| matches!(typ, Expr::StringLiteral(s) if s.value.to_str() == "frame"),
                )
                && args.find_argument_value("engine", 10).is_none()
                && frame_meta(checker, args.find_argument_value("meta", 9))
        }
        "read_sql_table" => {
            lists_every_argument(args) && frame_meta(checker, args.find_argument_value("meta", 10))
        }
        "read_parquet" => {
            lists_every_argument(args)
                && args
                    .find_argument_value("columns", 1)
                    .is_none_or(|columns| {
                        direct_or_assigned(checker, columns, |value| {
                            matches!(value, Expr::NoneLiteral(_) | Expr::Tuple(_))
                                || is_column_list(checker, value)
                        })
                    })
        }
        "from_pandas" => args.find_argument_value("data", 0).is_some_and(|data| {
            direct_or_assigned(checker, data, |value| {
                pandas_constructor(checker, value, "DataFrame")
            })
        }),
        _ => false,
    }
}

fn frame_meta(checker: &Checker<'_>, meta: Option<&Expr>) -> bool {
    meta.is_none_or(|value| {
        matches!(value, Expr::NoneLiteral(_) | Expr::Dict(_))
            || pandas_constructor(checker, value, "DataFrame")
    })
}

fn pandas_constructor(checker: &Checker<'_>, expr: &Expr, member: &str) -> bool {
    matches!(expr, Expr::Call(call) if checker.semantic().matches_qualified_name(&call.func, &["pandas", member])
        && visible_head(checker, &call.func)
        && checker.resolves_unambiguously_to_module(&call.func, "pandas"))
}

fn is_column_list(checker: &Checker<'_>, key: &Expr) -> bool {
    matches!(key, Expr::List(_) | Expr::ListComp(_)) || pandas_constructor(checker, key, "Index")
}

// `frame.columns`, `frame.dtypes.index` or `frame.dtypes[mask].index`.
fn is_frame_index(checker: &Checker<'_>, key: &Expr, frame: &Expr) -> bool {
    let (Expr::Attribute(attr), Expr::Name(frame)) = (key, frame) else {
        return false;
    };
    let source = match attr.attr.as_str() {
        "columns" => &*attr.value,
        "index" => {
            let dtypes = match &*attr.value {
                Expr::Subscript(filtered) => &*filtered.value,
                other => other,
            };
            let Expr::Attribute(dtypes) = dtypes else {
                return false;
            };
            if dtypes.attr.as_str() != "dtypes" {
                return false;
            }
            &*dtypes.value
        }
        _ => return false,
    };
    let sem = checker.semantic();
    matches!(source, Expr::Name(name) if sem.resolve_name(name).is_some_and(|id| Some(id) == sem.resolve_name(frame)))
}
