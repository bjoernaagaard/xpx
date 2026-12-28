use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, whitespace::indentation};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/comprehension-among-arguments",
    name: "comprehension-among-arguments",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Name comprehensions passed alongside other arguments.",
};

const MESSAGE: &str = "This comprehension is one of several arguments of a call. Give it a name on the line above, and pass the name.";

pub fn check(checker: &mut Checker<'_>, expr: &Expr) {
    let Some(Expr::Call(call)) = checker.semantic().current_expression_parent() else {
        return;
    };
    if call.arguments.len() < 2 || call.func.range() == expr.range() {
        return;
    }
    let keyword = call
        .arguments
        .keywords
        .iter()
        .find(|kw| kw.value.range() == expr.range());
    if keyword.is_some_and(|kw| kw.arg.is_none()) {
        return;
    }
    let fix = bind(checker, expr, call, keyword.and_then(|k| k.arg.as_deref()));
    checker.report_full(&RULE, RULE.severity, expr.range(), MESSAGE, fix);
}

fn bind(checker: &Checker<'_>, expr: &Expr, call: &ExprCall, keyword: Option<&str>) -> Option<Fix> {
    let stmt = super::direct_statement(checker, call.range())?;
    let indent = indentation(checker.source(), stmt)?;
    let args = &call.arguments;
    if args.args.iter().any(Expr::is_starred_expr)
        || args.keywords.iter().any(|kw| kw.arg.is_none())
        || args.iter_source_order().next()?.value().range() != expr.range()
    {
        return None;
    }
    match call.func.as_ref() {
        Expr::Name(_) => {}
        Expr::Attribute(a)
            if a.value
                .as_name_expr()
                .is_some_and(|n| !checker.semantic().current_scope().has(n.id.as_str())) => {}
        _ => return None,
    }
    let name = if let Some(keyword) = keyword {
        keyword.to_owned()
    } else {
        let item = match expr {
            Expr::ListComp(c) => &c.elt,
            Expr::SetComp(c) => &c.elt,
            Expr::Generator(c) => &c.elt,
            Expr::DictComp(c) => &c.value,
            _ => return None,
        };
        super::plural(item)?
    };
    if !super::free_local(checker, &name) {
        return None;
    }
    let nl = checker.stylist().line_ending().as_str();
    let value = checker.slice(expr);
    Some(Fix::unsafe_edits(
        Edit::insertion(format!("{name} = {value}{nl}{indent}"), stmt.start()),
        [Edit::range_replacement(name, expr.range())],
    ))
}
