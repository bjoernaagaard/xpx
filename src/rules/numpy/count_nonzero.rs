use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_python_semantic::Modules;
use ruff_text_size::Ranged;

use super::{elementwise_comparison, has_comment, numpy_attr, numpy_fix};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/count-nonzero",
    name: "count-nonzero",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
    summary: "Count matches with count_nonzero or test for any match with any.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, name: &str) {
    if call.arguments.len() != 1 {
        return;
    }
    let Some(value) = call.arguments.find_positional(0) else {
        return;
    };
    if name == "sum" {
        if comparison(value)
            && let Some(attr) = numpy_attr(checker, &call.func)
        {
            check_sum(checker, call, attr);
        }
        return;
    }
    if !checker.semantic().match_builtin_expr(&call.func, "len") {
        return;
    }
    let Some((np, condition)) = condition(checker, value) else {
        return;
    };
    let fix = numpy_fix(
        checker,
        call.range(),
        np,
        "",
        &format!("count_nonzero({})", checker.slice(condition)),
    );
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "Use numpy.count_nonzero to count matches without building an intermediate array.",
        fix,
    );
}

fn check_sum(checker: &mut Checker<'_>, call: &ExprCall, attr: &ruff_python_ast::ExprAttribute) {
    use ruff_python_ast::CmpOp;
    if let Some(Expr::Compare(parent)) = checker.semantic().current_expression_parent()
        && let [left, right, ..] = &*parent.operands
        && left.range() == call.range()
        && parent.ops.first() == Some(&CmpOp::Gt)
        && checker.slice(right) == "0"
    {
        if parent.ops.len() != 1 {
            return;
        }
        let fix = (!has_comment(checker, parent)).then(|| {
            let text = format!(
                "{}.any{}",
                checker.slice(&*attr.value),
                checker.slice(&call.arguments)
            );
            let edit = Edit::range_replacement(text, parent.range());
            if checker.semantic().seen_module(Modules::PANDAS) {
                Fix::unsafe_edit(edit)
            } else {
                Fix::safe_edit(edit)
            }
        });
        checker.report_full(
            &RULE,
            RULE.severity,
            parent.range(),
            "Use numpy.any to check whether there is a match without counting every match.",
            fix,
        );
        return;
    }
    checker.report_with_fix(
        &RULE,
        call.range(),
        "Use numpy.count_nonzero to count the true values in a comparison.",
        Fix::unsafe_edit(Edit::range_replacement(
            "count_nonzero".to_owned(),
            attr.attr.range(),
        )),
    );
}

fn comparison(expr: &Expr) -> bool {
    matches!(expr,Expr::Compare(c) if elementwise_comparison(c))
}

fn condition<'a>(checker: &Checker<'a>, value: &'a Expr) -> Option<(Option<&'a str>, &'a Expr)> {
    let (call, names) = match value {
        Expr::Subscript(s)
            if comparison(&s.slice) && !checker.semantic().seen_module(Modules::PANDAS) =>
        {
            return Some((None, &s.slice));
        }
        Expr::Subscript(s) if checker.slice(&*s.slice) == "0" => {
            (s.value.as_call_expr()?, ["where", "nonzero"])
        }
        Expr::Call(c) => (c, ["flatnonzero", "argwhere"]),
        _ => return None,
    };
    let attr = numpy_attr(checker, &call.func)?;
    if call.arguments.len() != 1 || !names.contains(&attr.attr.as_str()) {
        return None;
    }
    Some((
        Some(checker.slice(&*attr.value)),
        call.arguments.find_positional(0)?,
    ))
}
