use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Stmt, token::TokenKind};
use ruff_text_size::Ranged;
use ruff_text_size::TextRange;

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/sparse-matrix-api",
    name: "sparse-matrix-api",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Prefer the sparse array API for new SciPy code.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, member: &str) {
    if matches!(&*call.func,Expr::Name(n) if n.id.as_str()!=member) {
        return;
    }
    let replacement = match member {
        "eye" | "identity" => "eye_array",
        "diags" => "diags_array",
        "spdiags" => "dia_array",
        "rand" | "random" => "random_array",
        "bmat" => "block_array",
        "csr_matrix" => "csr_array",
        "csc_matrix" => "csc_array",
        "coo_matrix" => "coo_array",
        "lil_matrix" => "lil_array",
        "dok_matrix" => "dok_array",
        "bsr_matrix" => "bsr_array",
        "dia_matrix" => "dia_array",
        _ => return,
    };
    if chose_matrix(checker, call) {
        return;
    }
    if !member.ends_with("_matrix") {
        checker.report(
            RULE.since("1.12"),
            call.range(),
            format!("{member} returns a sparse matrix. Use {replacement} for a sparse array and check its different arguments."),
        );
        return;
    }
    let (span, fix) = if let Expr::Attribute(attr) = &*call.func {
        (
            attr.range(),
            Some(Fix::unsafe_edit(Edit::range_replacement(
                replacement.into(),
                attr.attr.range(),
            ))),
        )
    } else {
        (call.range(), None)
    };
    checker.report_full(
        RULE.since("1.8"),
        RULE.severity,
        span,
        format!("{member} builds a sparse matrix. Use {replacement} in new code. On sparse arrays, * and ** are elementwise and a row slice is one-dimensional."),
        fix,
    );
}

fn chose_matrix(checker: &Checker<'_>, call: &ExprCall) -> bool {
    let semantic = checker.semantic();
    semantic.current_statements().any(|stmt| match stmt {
        Stmt::If(branch) => {
            checker.slice(&*branch.test).contains("matrix")
                || branch.elif_else_clauses.iter().any(|clause| {
                    clause.range().contains_range(call.range())
                        && clause
                            .test
                            .as_ref()
                            .is_some_and(|test| checker.slice(test).contains("matrix"))
                })
        }
        Stmt::FunctionDef(_) => mentions_array(checker, stmt.range()),
        _ => false,
    }) || semantic.current_expressions().any(|expr| {
        matches!(expr, Expr::List(_) | Expr::Tuple(_) | Expr::Dict(_))
            && mentions_array(checker, expr.range())
    })
}

// The spec counts any identifier, including parameters and import names,
// but ignores strings and comments that mention the array API.
fn mentions_array(checker: &Checker<'_>, range: TextRange) -> bool {
    checker.tokens().in_range(range).iter().any(|token| {
        token.kind() == TokenKind::Identifier
            && matches!(
                checker.slice(token),
                "csr_array"
                    | "csc_array"
                    | "coo_array"
                    | "lil_array"
                    | "dok_array"
                    | "bsr_array"
                    | "dia_array"
                    | "sparray"
                    | "eye_array"
                    | "diags_array"
                    | "random_array"
                    | "block_array"
            )
    })
}
