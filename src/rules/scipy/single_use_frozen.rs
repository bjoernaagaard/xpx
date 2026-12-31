use ruff_python_ast::{Expr, ExprAttribute, ExprCall, Number, Operator};
use ruff_source_file::LineRanges;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/single-use-frozen",
    name: "single-use-frozen",
    pack: Pack::Scipy,
    severity: Severity::Info,
    fix_safety: FixSafety::None,
    summary: "Call the distribution method directly instead of freezing a one-use object.",
};

pub fn check<'a>(
    checker: &mut Checker<'a>,
    call: &'a ExprCall,
    attr: &'a ExprAttribute,
    frozen: &'a ExprCall,
) {
    let method = attr.attr.as_str();
    if checker.in_loop()
        || in_comprehension(checker)
        || super::has_comment(checker, call)
        || super::in_compat_code(checker)
        || checker.source().contains_line_break(frozen.func.range())
        || has_competing_parent(checker, call)
    {
        return;
    }
    let Some(args) = direct_args(checker, call, attr, frozen, method) else {
        return;
    };
    let dist = checker.slice(&*frozen.func);
    checker.report(
        &RULE,
        call.range(),
        format!(
            "Call {dist}.{method}({args}) directly instead of freezing {dist} for one evaluation."
        ),
    );
}

fn direct_args(
    checker: &Checker<'_>,
    call: &ExprCall,
    attr: &ExprAttribute,
    frozen: &ExprCall,
    method: &str,
) -> Option<String> {
    let (args, kws) = (&*call.arguments.args, &*call.arguments.keywords);
    let (fargs, fkws) = (&*frozen.arguments.args, &*frozen.arguments.keywords);
    let matches_dist =
        |expected| super::distribution_matches(checker, &attr.value, |dist| dist == expected);
    match (method, args, kws, fargs, fkws) {
        ("sf", [x], [], [a, b], [])
            if is_simple(x) && is_simple(a) && is_simple(b) && matches_dist("f") =>
        {
            Some(format!(
                "{}, {}, {}",
                super::argument_text(checker, call, x),
                super::argument_text(checker, frozen, a),
                super::argument_text(checker, frozen, b),
            ))
        }
        ("sf", [x], [], [df], []) if is_simple(x) && is_simple(df) && matches_dist("chi2") => {
            Some(format!(
                "{}, {}",
                super::argument_text(checker, call, x),
                super::argument_text(checker, frozen, df),
            ))
        }
        ("ppf", [p], [], [df], []) if is_simple(p) && is_simple(df) && matches_dist("t") => {
            Some(format!(
                "{}, {}",
                super::argument_text(checker, call, p),
                super::argument_text(checker, frozen, df),
            ))
        }
        ("var", [], [], [nu], []) if is_simple(nu) && matches_dist("gennorm") => {
            Some(super::argument_text(checker, frozen, nu).to_owned())
        }
        ("var", [], [], [], [kw])
            if kw.arg.as_deref() == Some("beta")
                && is_simple(&kw.value)
                && matches_dist("gennorm") =>
        {
            Some(format!("beta={}", super::keyword_value(checker, kw)))
        }
        _ => None,
    }
}

fn is_simple(expr: &Expr) -> bool {
    matches!(expr, Expr::Name(n) if n.ctx.is_load())
        || matches!(expr, Expr::NumberLiteral(n) if matches!(n.value, Number::Int(_) | Number::Float(_)))
}

fn in_comprehension(checker: &Checker<'_>) -> bool {
    checker.semantic().current_expressions().any(|expr| {
        matches!(
            expr,
            Expr::ListComp(_) | Expr::SetComp(_) | Expr::DictComp(_) | Expr::Generator(_)
        )
    })
}

fn has_competing_parent(checker: &Checker<'_>, call: &ExprCall) -> bool {
    match checker.semantic().current_expression_parent() {
        Some(Expr::BinOp(bin)) => bin.op == Operator::Sub,
        Some(Expr::Call(parent)) => {
            parent.arguments.args.first().map(Ranged::range) == Some(call.range())
                && super::module_member(checker, &parent.func, "numpy", "log")
        }
        _ => false,
    }
}
