use ruff_diagnostics::Fix;
use ruff_python_ast::helpers::is_const_true;
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{ExprCall, Stmt};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::remove_keyword_argument;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "pymoo/unread-history",
    name: "unread-history",
    pack: Pack::Pymoo,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Drop save_history from a run whose history the file never reads.",
};

const MESSAGE: &str = "save_history=True keeps a deep copy of the algorithm for every generation, \
                       and this file never reads history. A run of 200 generations with 100 \
                       solutions took 2.6 times as long, and its result pickled to 20.3 MB against \
                       0.13 MB, with the same F. Drop save_history, or record the values you need \
                       in a Callback.";

/// Check a call of `pymoo.optimize.minimize`.
pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(keyword) = call.arguments.find_keyword("save_history") else {
        return;
    };
    // The caller of a function can read the history of the result that it returns.
    if !is_const_true(&keyword.value)
        || checker
            .semantic()
            .current_statements()
            .any(|stmt| matches!(stmt, Stmt::FunctionDef(_) | Stmt::ClassDef(_)))
        || can_read_history(checker)
    {
        return;
    }
    let fix = remove_keyword_argument(&call.arguments, keyword, checker.tokens(), checker.source())
        .map(Fix::unsafe_edit);
    checker.report_full(&RULE, RULE.severity, keyword.range(), MESSAGE, fix);
}

/// Returns `true` if the file has an attribute or a text that names the history, or a module that
/// writes whole objects to a file.
fn can_read_history(checker: &Checker<'_>) -> bool {
    let mut after_dot = false;
    checker.tokens().iter().any(|token| {
        if matches!(
            token.kind(),
            TokenKind::NonLogicalNewline
                | TokenKind::Comment
                | TokenKind::Newline
                | TokenKind::Indent
                | TokenKind::Dedent
        ) {
            return false;
        }
        let is_member = std::mem::replace(&mut after_dot, token.kind() == TokenKind::Dot);
        let names_history = || checker.slice(token).contains("history");
        match token.kind() {
            TokenKind::Identifier => {
                matches!(checker.slice(token), "dill" | "pickle" | "joblib")
                    || (is_member && names_history())
            }
            TokenKind::String | TokenKind::FStringMiddle | TokenKind::TStringMiddle => {
                names_history()
            }
            _ => false,
        }
    })
}
