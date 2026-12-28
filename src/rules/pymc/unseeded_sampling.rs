use std::path::{Component, Path};

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Arguments, Expr, ExprCall, Number, UnaryOp};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pymc/unseeded-sampling",
    name: "unseeded-sampling",
    pack: Pack::Pymc,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Require a non-negative `random_seed=` on PyMC sampling calls.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    if let Some(kw) = call.arguments.find_keyword("random_seed") {
        if is_neg_one(&kw.value) {
            let fix = Fix::unsafe_edit(Edit::range_replacement(
                "random_seed=0".to_string(),
                kw.range(),
            ));
            checker.report_full(
                &RULE,
                Severity::Error,
                kw.range(),
                "random_seed=-1 raises ValueError in PyMC 6. Pass a non-negative integer seed (for example random_seed=0) or a numpy.random.Generator.",
                Some(fix),
            );
        } else if kw.value.is_none_literal_expr() && !is_ignored_test_path(checker.path()) {
            let fix = Fix::unsafe_edit(Edit::range_replacement(
                "random_seed=0".to_string(),
                kw.range(),
            ));
            checker.report_full(
                &RULE,
                Severity::Warning,
                kw.range(),
                "random_seed=None draws unseeded samples in PyMC and changes posterior or predictive draws across runs. Pass random_seed=0 (or a seeded numpy.random.Generator).",
                Some(fix),
            );
        }
        return;
    }

    if is_ignored_test_path(checker.path())
        || call.arguments.args.iter().any(Expr::is_starred_expr)
        || call.arguments.keywords.iter().any(|kw| kw.arg.is_none())
    {
        return;
    }

    let func = checker.slice(call.func.as_ref());
    let message = format!(
        "{func} without a fixed random_seed= draws different posterior or predictive samples on every run. Pass random_seed=0 (or a seeded numpy.random.Generator)."
    );
    let fix = append_keyword_edit(checker, &call.arguments, "random_seed=0").map(Fix::unsafe_edit);
    checker.report_full(&RULE, Severity::Warning, call.range(), message, fix);
}

fn is_neg_one(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::UnaryOp(unary)
            if unary.op == UnaryOp::USub
                && matches!(
                    unary.operand.as_ref(),
                    Expr::NumberLiteral(num)
                        if matches!(&num.value, Number::Int(int) if int.as_u8() == Some(1))
                )
    )
}

fn is_ignored_test_path(path: &Path) -> bool {
    if path
        .components()
        .any(|component| matches!(component, Component::Normal(name) if name == "tests"))
    {
        return true;
    }
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let is_py = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("py"));
    file_name == "conftest.py"
        || (is_py && file_name.starts_with("test_"))
        || file_name.ends_with("_test.py")
}

fn append_keyword_edit(checker: &Checker<'_>, args: &Arguments, keyword: &str) -> Option<Edit> {
    if args.args.iter().any(Expr::is_generator_expr)
        || checker.indexer().comment_ranges().intersects(args.range())
    {
        return None;
    }
    let tokens = checker.tokens().in_range(args.range());
    let rpar = tokens.last()?;
    if rpar.kind() != TokenKind::Rpar {
        return None;
    }
    if args.is_empty() {
        return Some(Edit::insertion(keyword.to_string(), rpar.start()));
    }
    let last_non_trivia = tokens[..tokens.len().saturating_sub(1)]
        .iter()
        .rev()
        .find(|t| !t.kind().is_trivia() && t.kind() != TokenKind::Comma)?;
    Some(Edit::insertion(
        format!(", {keyword}"),
        last_non_trivia.end(),
    ))
}
