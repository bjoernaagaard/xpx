use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

use super::{has_unpacking, keyword, string_keyword};
use crate::rules::arch::append_keyword;
use ruff_diagnostics::Fix;
use ruff_python_ast::{Expr, ExprCall, Number, Stmt};
use ruff_python_semantic::Imported;
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "mapie/unseeded-resampling",
    name: "unseeded-resampling",
    pack: Pack::Mapie,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Set random_state for reproducible MAPIE resampling.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    if has_unpacking(call) || keyword(call, "random_state").is_some() {
        return;
    }
    let message = match name {
        "CrossConformalRegressor"
        | "CrossConformalClassifier"
        | "CrossConformalizedQuantileRegressor" => {
            if let Some(cv) = keyword(call, "cv") {
                let text = checker.slice(cv);
                if !integer(cv)
                    || !text.bytes().all(|c| c.is_ascii_digit())
                    || matches!(text, "0" | "1")
                {
                    return;
                }
            }
            "Pass random_state to make shuffled cross-conformal folds reproducible."
        }
        "JackknifeAfterBootstrapRegressor"
        | "Subsample"
        | "BlockBootstrap"
        | "train_conformalize_test_split" => {
            if matches!(checker.semantic().current_statement(), Stmt::Expr(e) if e.value.range() == call.range())
                || keyword(call, "shuffle")
                    .and_then(Expr::as_boolean_literal_expr)
                    .is_some_and(|b| !b.value)
                || keyword(call, "resampling").is_some_and(|v| !integer(v))
            {
                return;
            }
            "Pass random_state to draw the same samples on each run."
        }
        "SplitConformalClassifier"
            if matches!(
                string_keyword(call, "conformity_score"),
                Some("aps" | "raps")
            ) =>
        {
            "The aps and raps scores draw a random number for each row. Pass random_state for reproducible prediction sets."
        }
        _ => return,
    };
    if seeded(checker) {
        return;
    }
    let fix = append_keyword(checker, &call.arguments, "random_state=0").map(Fix::unsafe_edit);
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

fn integer(expr: &Expr) -> bool {
    matches!(expr, Expr::NumberLiteral(n) if matches!(n.value, Number::Int(_)))
}

// The exemption is file-wide, including calls inside functions. Inspect only
// references to NumPy imports, without another walk of the module.
fn seeded(checker: &Checker<'_>) -> bool {
    let semantic = checker.semantic();
    semantic.scopes.iter().any(|scope| {
        scope.binding_ids().any(|id| {
            let binding = semantic.binding(id);
            let Some(import) = binding.as_any_import() else {
                return false;
            };
            if import.qualified_name().segments() != ["numpy"] {
                return false;
            }
            binding.references().any(|id| {
                let Some(node) = semantic.reference(id).expression_id() else {
                    return false;
                };
                // The parents of np in np.random.seed(...) are two attributes and a call.
                let Some(Expr::Call(call)) = semantic.expressions(node).nth(3) else {
                    return false;
                };
                checker.resolves_unambiguously_to_module(&call.func, "numpy")
                    && semantic.matches_qualified_name(&call.func, &["numpy", "random", "seed"])
            })
        })
    })
}
