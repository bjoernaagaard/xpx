use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Expr, ExprBinOp, ExprCall, Operator};
use ruff_python_semantic::ScopeKind;
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/normal-consistent-mad",
    name: "normal-consistent-mad",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use scale=normal for a normal-consistent median absolute deviation.",
};

pub fn check<'a>(checker: &mut Checker<'a>, bin: &'a ExprBinOp) {
    let factor =
        |expr: &Expr| expr.is_number_literal_expr() && checker.slice(expr).starts_with("1.4826");
    let value = match bin.op {
        Operator::Mult if factor(&bin.left) => &*bin.right,
        Operator::Mult if factor(&bin.right) => &*bin.left,
        Operator::Div if normal_quantile(checker, &bin.right) => &*bin.left,
        Operator::Mult if scaled_variable(checker, bin) => {
            checker.report(&RULE, bin.range(), "Pass scale=\"normal\" to median_abs_deviation and remove the separate scaling constant.");
            return;
        }
        _ => return,
    };
    let Expr::Call(call) = value else { return };
    if !is_mad(checker, call)
        || call.arguments.find_keyword("scale").is_some()
        || call.arguments.args.len() >= 4
    {
        return;
    }
    checker.report_full(&RULE,RULE.severity,bin.range(),
        "Use median_abs_deviation with scale=\"normal\" to divide by norm.ppf(0.75) at full precision.",
        rewrite(checker, bin, call));
}

fn is_mad(checker: &Checker<'_>, call: &ExprCall) -> bool {
    checker
        .semantic()
        .matches_qualified_name(&call.func, &["scipy", "stats", "median_abs_deviation"])
        && checker.resolves_unambiguously_to_module(&call.func, "scipy")
}

fn normal_quantile(checker: &Checker<'_>, expr: &Expr) -> bool {
    matches!(expr, Expr::Call(call) if matches!(&*call.arguments.args, [q] if checker.slice(q) == "0.75")
        && call.arguments.keywords.is_empty()
        && checker.semantic().matches_qualified_name(&call.func, &["scipy","stats","norm","ppf"])
        && checker.resolves_unambiguously_to_module(&call.func, "scipy"))
}

fn scaled_variable<'a>(checker: &Checker<'a>, bin: &'a ExprBinOp) -> bool {
    let (Expr::Name(k), Expr::Name(mad)) = (&*bin.left, &*bin.right) else {
        return false;
    };
    let semantic = checker.semantic();
    semantic
        .resolve_name(k)
        .is_some_and(|id| semantic.binding(id).scope.is_global())
        && semantic.resolve_name(mad).is_some_and(|id| {
            matches!(
                semantic.scopes[semantic.binding(id).scope].kind,
                ScopeKind::Function(_)
            )
        })
        && checker.all_assignments_match(
            &bin.right,
            |rhs| matches!(rhs, Expr::Call(c) if is_mad(checker,c)),
        )
        && checker.all_assignments_match(&bin.left, |rhs| {
            any_over_expr(rhs, |expr| normal_quantile(checker, expr))
        })
}

fn rewrite(checker: &Checker<'_>, bin: &ExprBinOp, call: &ExprCall) -> Option<Fix> {
    if super::has_comment(checker, bin)
        || !super::rewriteable_call(checker, call)
        || call.arguments.is_empty()
    {
        return None;
    }
    let last = checker
        .tokens()
        .in_range(call.arguments.range())
        .iter()
        .rev()
        .filter(|t| !t.kind().is_trivia())
        .nth(1)?;
    let mut replacement = checker.slice(call).to_owned();
    let insertion = if last.kind() == TokenKind::Comma {
        " scale=\"normal\","
    } else {
        ", scale=\"normal\""
    };
    replacement.insert_str((last.end() - call.start()).to_usize(), insertion);
    Some(Fix::unsafe_edit(Edit::range_replacement(
        replacement,
        bin.range(),
    )))
}
