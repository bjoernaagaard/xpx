use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/sqlite-connect-keyword-arguments",
    name: "sqlite-connect-keyword-arguments",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Pass sqlite3.connect and sqlite3.Connection options as keyword arguments.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let [database, timeout, ..] = call.arguments.args.as_ref() else {
        return;
    };
    let sem = checker.semantic();
    let matches_target = sem.matches_qualified_name(&call.func, &["sqlite3", "connect"])
        || sem.matches_qualified_name(&call.func, &["sqlite3", "Connection"])
        || sem.matches_qualified_name(&call.func, &["sqlite3", "dbapi2", "connect"])
        || sem.matches_qualified_name(&call.func, &["sqlite3", "dbapi2", "Connection"]);
    if database.is_starred_expr()
        || timeout.is_starred_expr()
        || !matches_target
        || !checker.resolves_unambiguously_to_module(&call.func, "sqlite3")
    {
        return;
    }
    checker.report(
        &RULE,
        timeout.range(),
        "Python 3.15 accepts only the database positionally in sqlite3.connect and sqlite3.Connection. Name the remaining options, starting with timeout=.",
    );
}
