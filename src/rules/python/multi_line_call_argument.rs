use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, helpers::any_over_expr, whitespace::indentation};
use ruff_source_file::LineRanges;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/multi-line-call-argument",
    name: "multi-line-call-argument",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Bind multiline calls to local names before passing them as arguments.",
};

const MESSAGE: &str = "This call runs over several lines inside the arguments of another call. Give its result a name on the line above, and pass the name.";

pub fn check(checker: &mut Checker<'_>, inner: &ExprCall) {
    let Some(Expr::Call(outer)) = checker.semantic().current_expression_parent() else {
        return;
    };
    if outer.func.range() == inner.range() || !checker.source().contains_line_break(inner.range()) {
        return;
    }
    let keyword = outer
        .arguments
        .keywords
        .iter()
        .find(|k| k.value.range() == inner.range());
    if keyword.is_some_and(|k| k.arg.is_none()) {
        return;
    }
    let fix = bind(
        checker,
        inner,
        outer,
        keyword.and_then(|k| k.arg.as_deref()),
    );
    checker.report_full(&RULE, RULE.severity, inner.range(), MESSAGE, fix);
}

fn bind(
    checker: &Checker<'_>,
    inner: &ExprCall,
    outer: &ExprCall,
    keyword: Option<&str>,
) -> Option<Fix> {
    let stmt = super::direct_statement(checker, outer.range())?;
    let indent = indentation(checker.source(), stmt)?;
    let first = outer.arguments.iter_source_order().next()?.value();
    if first.range() != inner.range() || any_over_expr(first, Expr::is_named_expr) {
        return None;
    }
    match outer.func.as_ref() {
        Expr::Name(_) => {}
        Expr::Attribute(a) if a.value.is_name_expr() => {}
        _ => return None,
    }
    let name = if let Some(key) = keyword {
        key.to_owned()
    } else {
        format!("{}_result", super::leaf_name(&inner.func)?)
    };
    if !super::free_local(checker, &name) {
        return None;
    }
    let nl = checker.stylist().line_ending().as_str();
    let value = checker.slice(inner);
    let rhs = if checker
        .source()
        .contains_line_break(ruff_text_size::TextRange::new(
            inner.start(),
            inner.arguments.start(),
        )) {
        format!("({value})")
    } else {
        value.to_owned()
    };
    Some(Fix::unsafe_edits(
        Edit::insertion(format!("{name} = {rhs}{nl}{indent}"), stmt.start()),
        [Edit::range_replacement(name, inner.range())],
    ))
}
