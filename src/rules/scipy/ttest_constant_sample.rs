use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::pandas::is_test_path;
use ruff_python_ast::{Expr, ExprCall, Stmt, helpers::any_over_stmt};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/ttest-constant-sample",
    name: "ttest-constant-sample",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Handle constant samples before calling a SciPy t-test.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, member: &str) {
    let sample = match member {
        "ttest_1samp" => "the sample",
        "ttest_rel" => "the paired differences",
        "ttest_ind" => "either sample",
        _ => return,
    };
    if is_test_path(checker.path())
        || checker
            .semantic()
            .current_statements()
            .any(|stmt| matches!(stmt, Stmt::FunctionDef(_)) && any_over_stmt(stmt, is_guard))
    {
        return;
    }
    checker.report(
        &RULE,call.range(),
        format!("{member} can emit a precision-loss RuntimeWarning for constant nonzero input. Check whether {sample} is constant with np.ptp before the call and handle that case explicitly."),
    );
}

// The guard can operate on a derived value such as the paired difference.
// Its presence anywhere in the function is enough under the spec.
fn is_guard(expr: &Expr) -> bool {
    let Expr::Call(call) = expr else { return false };
    let name = match &*call.func {
        Expr::Name(n) => n.id.as_str(),
        Expr::Attribute(attr) => attr.attr.as_str(),
        _ => return false,
    };
    matches!(
        name,
        "ptp" | "catch_warnings" | "simplefilter" | "filterwarnings"
    )
}
