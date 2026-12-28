use super::{numpy_attr, one_arg, same, unsafe_replacement};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{
    CmpOp, Expr, ExprCall, ExprListComp, Stmt,
    helpers::{any_over_body, any_over_expr},
};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/mask-per-label",
    name: "mask-per-label",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Compare all labels at once or group the data before reducing it.",
};

pub fn check(checker: &mut Checker<'_>, expr: &Expr) {
    match expr {
        Expr::ListComp(list) => {
            let Some(Expr::Call(call)) = checker.semantic().current_expression_parent() else {
                return;
            };
            let Some(func) = numpy_attr(checker, &call.func) else {
                return;
            };
            if !matches!(func.attr.as_str(), "array" | "asarray" | "stack" | "vstack")
                || !call
                    .arguments
                    .args
                    .iter()
                    .any(|e| e.range() == list.range())
            {
                return;
            }
            if !list.generators.iter().any(|g| {
                g.target.is_name_expr()
                    && any_over_expr(&list.elt, |e| compared(e, &g.target).is_some())
            }) {
                return;
            }
            let fix = broadcast(checker, call, list, checker.slice(&*func.value))
                .and_then(|text| unsafe_replacement(checker, call, text));
            checker.report_full(
                &RULE,
                RULE.severity,
                list.range(),
                "Compare all labels at once by broadcasting against np.arange(n)[:, None].",
                fix,
            );
        }
        Expr::Name(n) if n.ctx == ruff_python_ast::ExprContext::Store => {
            // Visit the loop target once, even if several subscripts use the mask.
            if let Stmt::For(f) = checker.semantic().current_statement()
                && f.target.range() == expr.range()
                && any_over_body(
                    &f.body,
                    |e| matches!(e,Expr::Subscript(s) if compared(&s.slice,expr).is_some()),
                )
            {
                checker.report(&RULE,f.range(),"This loop scans the array once per label. Group by label and reduce each group in one call.");
            }
        }
        _ => {}
    }
}

fn compared<'a>(expr: &'a Expr, target: &Expr) -> Option<&'a Expr> {
    let c = expr.as_compare_expr()?;
    let [a, b] = &*c.operands else { return None };
    (c.ops.as_ref() == [CmpOp::Eq] && same(b, target)).then_some(a)
}

fn broadcast(
    checker: &Checker<'_>,
    call: &ExprCall,
    list: &ExprListComp,
    np: &str,
) -> Option<String> {
    one_arg(call)?;
    let [g] = list.generators.as_slice() else {
        return None;
    };
    let range = g.iter.as_call_expr()?;
    if g.is_async
        || !g.ifs.is_empty()
        || !checker.semantic().match_builtin_expr(&range.func, "range")
    {
        return None;
    }
    let n = checker.slice(one_arg(range)?);
    let (test, weights) = if let Expr::Call(where_call) = &*list.elt {
        let [test, weights, fill] = &*where_call.arguments.args else {
            return None;
        };
        if !where_call.arguments.keywords.is_empty()
            || numpy_attr(checker, &where_call.func)?.attr.as_str() != "where"
            || !weights.is_name_expr()
            || same(weights, &g.target)
            || !matches!(checker.slice(fill), "0" | "0.0")
        {
            return None;
        }
        (test, Some(checker.slice(weights)))
    } else {
        (&*list.elt, None)
    };
    let labels = compared(test, &g.target)?;
    if !labels.is_name_expr() || same(labels, &g.target) {
        return None;
    }
    let mask = format!("{} == {np}.arange({n})[:, None]", checker.slice(labels));
    Some(if let Some(w) = weights {
        // The current expression is the comprehension, one level below
        // the array call being replaced.
        if checker
            .semantic()
            .current_expression_grandparent()
            .is_some()
        {
            format!("(({mask}) * {w})")
        } else {
            format!("({mask}) * {w}")
        }
    } else {
        format!("({mask})")
    })
}
