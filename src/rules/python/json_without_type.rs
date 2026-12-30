use ruff_python_ast::{Expr, ExprCall, Stmt};
use ruff_python_semantic::ScopeKind;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::last_identifier;

pub static RULE: RuleMeta = RuleMeta {
    id: "python/json-without-type",
    name: "json-without-type",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Return a named shape from JSON decoding.",
};

const MESSAGE: &str = "This returns Any to the caller, so nothing names the shape of the data. Read the fields here, and return a NamedTuple, such as Quote(**json.loads(body)).";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let sem = checker.semantic();
    let Stmt::Return(ret) = sem.current_statement() else {
        return;
    };
    let Some(mut value) = ret.value.as_deref() else {
        return;
    };
    if !super::module_member(checker, &call.func, "json", "loads")
        && !super::module_member(checker, &call.func, "json", "load")
    {
        return;
    }
    let direct = value.range() == call.range();
    for _ in 0..2 {
        let Expr::Subscript(sub) = value else { break };
        value = &sub.value;
    }
    if value.range() != call.range() {
        return;
    }
    if direct && typed_return(checker) {
        return;
    }
    checker.report(&RULE, call.range(), MESSAGE);
}

fn typed_return(checker: &Checker<'_>) -> bool {
    let sem = checker.semantic();
    let ScopeKind::Function(func) = sem.current_scope().kind else {
        return false;
    };
    let Some(Expr::Name(shape)) = func.returns.as_deref() else {
        return false;
    };
    sem.scopes.iter().any(|scope| {
        let ScopeKind::Class(class) = scope.kind else {
            return false;
        };
        class.name.as_str() == shape.id
            && class
                .bases()
                .iter()
                .any(|base| last_identifier(base) == Some("TypedDict"))
    })
}
