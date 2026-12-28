use super::{argument_range, resolves_to};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/legacy-testing-helper",
    name: "legacy-testing-helper",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use assert statements and pytest.raises in place of legacy testing helpers.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    let semantic = checker.semantic();
    let imported = resolves_to(checker, &call.func, "numpy")
        && semantic.matches_qualified_name(&call.func, &["numpy", "testing", name]);
    let bare = call.func.is_name_expr() && semantic.lookup_symbol(name).binding_id().is_none();
    if name != "assert_" {
        if imported || bare && checker.module_body().iter().any(testing_star) {
            checker.report(
                &RULE,
                call.range(),
                "Use pytest.raises around the call and match the expected exception message.",
            );
        }
        return;
    }
    let Stmt::Expr(stmt) = semantic.current_statement() else {
        return;
    };
    let args = &call.arguments;
    if !(imported || bare && checker.module_body().iter().any(testing_star))
        || stmt.value.range() != call.range()
        || !args.keywords.is_empty()
        || !matches!(args.len(), 1 | 2)
        || args.args.iter().any(Expr::is_starred_expr)
    {
        return;
    }
    let first = argument_range(checker, &args.args[0], args);
    let second = args
        .args
        .get(1)
        .map(|arg| argument_range(checker, arg, args));
    let multiline = |r| checker.slice(r).contains(['\n', '\r']);
    let wrap = multiline(first)
        || second.is_some_and(multiline)
        || args
            .args
            .iter()
            .any(|x| x.is_named_expr() || x.is_generator_expr());
    let render = |range| {
        if wrap {
            format!("({})", checker.slice(range))
        } else {
            checker.slice(range).to_owned()
        }
    };
    let condition = render(first);
    let text = match second {
        Some(msg) => format!("assert {condition}, {}", render(msg)),
        None => format!("assert {condition}"),
    };
    let preserved = checker
        .indexer()
        .comment_ranges()
        .comments_in_range(stmt.range())
        .iter()
        .all(|r| first.contains_range(*r) || second.is_some_and(|s| s.contains_range(*r)));
    let fix = preserved.then(|| Fix::unsafe_edit(Edit::range_replacement(text, stmt.range())));
    checker.report_full(
        &RULE,
        RULE.severity,
        stmt.range(),
        "Use an assert statement so pytest can show the compared values.",
        fix,
    );
}

fn testing_star(stmt: &Stmt) -> bool {
    let Stmt::ImportFrom(i) = stmt else {
        return false;
    };
    i.level == 0
        && i.module
            .as_ref()
            .is_some_and(|m| m.as_str() == "numpy.testing")
        && i.names.iter().any(|a| a.name.as_str() == "*")
}
