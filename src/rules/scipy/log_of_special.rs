use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall, OperatorPrecedence};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/log-of-special",
    name: "log-of-special",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use the logarithmic forms of scipy.special functions.",
};

pub fn check(checker: &mut Checker<'_>, log: &ExprCall, inner: &ExprCall) {
    let Some(name) = checker.semantic().resolve_qualified_name(&inner.func) else {
        return;
    };
    let ["scipy", "special", member] = name.segments() else {
        return;
    };
    let bare = inner.func.is_name_expr();
    let args = &inner.arguments;
    let positional = |count| args.args.len() == count && args.keywords.is_empty();
    let target = match *member {
        "ndtr" if bare || positional(1) => "log_ndtr",
        "gamma" if bare || positional(1) => "gammaln",
        "expit" if bare || positional(1) => "log_expit",
        "beta" if bare || positional(2) => "betaln",
        "softmax" => "log_softmax",
        "factorial"
            if positional(1)
                && !args.args[0].is_generator_expr()
                && OperatorPrecedence::from_expr(&args.args[0]) >= OperatorPrecedence::AddSub =>
        {
            "gammaln"
        }
        _ => return,
    };
    let comments = super::has_comment(checker, log);
    if comments && (!bare || *member == "factorial")
        || !checker.resolves_unambiguously_to_module(&inner.func, "scipy")
    {
        return;
    }
    let fix = if comments {
        None
    } else {
        rewrite(checker, log, inner, member, target)
    };
    let suggestion = if *member == "factorial" {
        "gammaln(n + 1)"
    } else {
        target
    };
    let since = match *member {
        "expit" => Some("1.8"),
        "softmax" => Some("1.5"),
        _ => None,
    };
    checker.report_full(
        RULE.bounded(since, None),
        RULE.severity, log.range(),
        format!("Taking the log of scipy.special.{member} can lose precision. Use scipy.special.{suggestion} directly."),
        fix,
    );
}

fn rewrite(
    checker: &Checker<'_>,
    log: &ExprCall,
    inner: &ExprCall,
    member: &str,
    target: &str,
) -> Option<Fix> {
    let func = match &*inner.func {
        Expr::Attribute(attr) => format!("{}.{target}", checker.slice(&*attr.value)),
        Expr::Name(_)
            if matches!(
                super::member_import(checker, "scipy.special", target, log.start()),
                Some((_, None))
            ) =>
        {
            target.to_owned()
        }
        _ => return None,
    };
    let replacement = if member == "factorial" {
        let n = super::argument_text(checker, inner, &inner.arguments.args[0]);
        format!("{func}({n} + 1)")
    } else {
        format!("{func}{}", checker.slice(&inner.arguments))
    };
    Some(super::replace_expression(checker, log.range(), replacement))
}
