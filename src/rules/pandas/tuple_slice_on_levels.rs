use ruff_diagnostics::{Edit, Fix, IsolationLevel};
use ruff_python_ast::{Expr, ExprCall, ExprSubscript, ExprTuple};
use ruff_text_size::{Ranged, TextRange, TextSize};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{has_comment, module_member, range_in_parent};

pub static RULE: RuleMeta = RuleMeta {
    id: "pandas/tuple-slice-on-levels",
    name: "tuple-slice-on-levels",
    pack: Pack::Pandas,
    severity: Severity::Info,
    fix_safety: FixSafety::Safe,
    summary: "Select index levels with `pd.IndexSlice` and a colon instead of `slice(None)`.",
};

/// Check `df.loc[("a", slice(None), 1), :]`.
pub fn check<'a>(checker: &mut Checker<'a>, subscript: &'a ExprSubscript) {
    if !checker.is_rule_enabled(&RULE)
        || !matches!(subscript.value.as_ref(), Expr::Attribute(attr) if attr.attr.as_str() == "loc")
    {
        return;
    }
    let selections = match subscript.slice.as_ref() {
        Expr::Tuple(tuple) if !tuple.parenthesized => tuple.elts.as_slice(),
        selection => std::slice::from_ref(selection),
    };
    for selection in selections {
        if let Expr::Tuple(levels) = selection
            && levels
                .iter()
                .any(|level| slice_call(checker, level).is_some())
        {
            check_levels(checker, levels);
        }
    }
}

fn check_levels(checker: &mut Checker<'_>, levels: &ExprTuple) {
    let start = "pd.IndexSlice writes a selection over index levels with the colon that a slice \
                 has everywhere else";
    let Some(colons) = with_colons(checker, levels) else {
        checker.report(
            &RULE,
            levels.range(),
            format!(
                "{start}, as in pd.IndexSlice[\"a\":\"c\", :] for (slice(\"a\", \"c\"), \
                 slice(None))."
            ),
        );
        return;
    };
    let message = format!(
        "{start}. Write pd.IndexSlice[{colons}] in place of the tuple, which is the same object."
    );
    let fix = module_member(checker, "pandas", "pd", "IndexSlice").map(|(index_slice, import)| {
        let fix = Fix::safe_edits(
            Edit::range_replacement(format!("{index_slice}[{colons}]"), levels.range()),
            import,
        );
        if !index_slice.starts_with("pd.")
            && !index_slice.starts_with("pandas.")
            && index_slice != "IndexSlice"
        {
            fix.isolate(IsolationLevel::Group(
                crate::diagnostic::IMPORT_ALIAS_ISOLATION_GROUP,
            ))
        } else {
            fix
        }
    });
    checker.report_full(&RULE, RULE.severity, levels.range(), message, fix);
}

/// Source of the levels between the parentheses, with a colon in place of each `slice(...)`.
fn with_colons(checker: &Checker<'_>, levels: &ExprTuple) -> Option<String> {
    let parenthesis = TextSize::from(1);
    let mut source = String::new();
    let mut position = levels.start() + parenthesis;
    for level in levels {
        // `IndexSlice[*keys, :]` is a syntax error before Python 3.11.
        if level.is_starred_expr() {
            return None;
        }
        if let Some(call) = slice_call(checker, level) {
            let range = range_in_parent(checker, level, levels.into());
            if has_comment(checker, range) {
                return None;
            }
            source.push_str(checker.slice(TextRange::new(position, range.start())));
            source.push_str(&colon_form(checker, call)?);
            position = range.end();
        }
    }
    source.push_str(checker.slice(TextRange::new(position, levels.end() - parenthesis)));
    Some(source)
}

/// `slice(...)` with the builtin `slice`.
fn slice_call<'a>(checker: &Checker<'_>, expr: &'a Expr) -> Option<&'a ExprCall> {
    expr.as_call_expr()
        .filter(|call| checker.semantic().match_builtin_expr(&call.func, "slice"))
}

/// `:` for `slice(None)`, `:b` for `slice(b)`, `a:b` for `slice(a, b)` and `a:b:c` for
/// `slice(a, b, c)`.
fn colon_form(checker: &Checker<'_>, call: &ExprCall) -> Option<String> {
    let bounds = call.arguments.args.as_ref();
    // A walrus or a generator needs parentheses that the call can omit.
    let is_plain = call.arguments.keywords.is_empty()
        && !bounds.iter().any(|bound| {
            matches!(
                bound,
                Expr::Starred(_) | Expr::Named(_) | Expr::Generator(_)
            )
        })
        && !has_comment(checker, call.range());
    let source =
        |bound: &Expr| checker.slice(range_in_parent(checker, bound, (&call.arguments).into()));
    match bounds {
        _ if !is_plain => None,
        [Expr::NoneLiteral(_)] => Some(":".to_string()),
        [stop] => Some(format!(":{}", source(stop))),
        [start, stop] => Some(format!("{}:{}", source(start), source(stop))),
        [start, stop, step] => Some(format!(
            "{}:{}:{}",
            source(start),
            source(stop),
            source(step)
        )),
        _ => None,
    }
}
