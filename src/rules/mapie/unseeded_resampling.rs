use crate::checker::Checker;
use crate::edits::append_keyword;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{has_keyword_unpacking, keyword_value};

use super::string_keyword;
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
    if has_keyword_unpacking(&call.arguments) || keyword_value(call, "random_state").is_some() {
        return;
    }
    let message = match name {
        "CrossConformalRegressor"
        | "CrossConformalClassifier"
        | "CrossConformalizedQuantileRegressor" => {
            if let Some(cv) = keyword_value(call, "cv") {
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
                || keyword_value(call, "shuffle")
                    .and_then(Expr::as_boolean_literal_expr)
                    .is_some_and(|b| !b.value)
                || keyword_value(call, "resampling").is_some_and(|v| !integer(v))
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
// references to NumPy imports in their own binding scope, without another walk of the module.
fn seeded(checker: &Checker<'_>) -> bool {
    let semantic = checker.semantic();
    semantic.scopes.iter().any(|scope| {
        if scope.uses_star_imports() {
            return false;
        }
        scope.binding_ids().any(|id| {
            let binding = semantic.binding(id);
            if semantic.rebinding_scopes(id).is_some() {
                return false;
            }
            let Some(import) = binding.as_any_import() else {
                return false;
            };
            let segs = import.qualified_name().segments();
            if !matches!(
                segs,
                ["numpy"] | ["numpy", "random"] | ["numpy", "random", "seed"]
            ) {
                return false;
            }
            binding.references().any(|ref_id| {
                let Some(node) = semantic.reference(ref_id).expression_id() else {
                    return false;
                };
                matches_seed_call(semantic, node, segs)
            })
        })
    })
}

fn matches_seed_call(
    semantic: &ruff_python_semantic::SemanticModel<'_>,
    node: ruff_python_semantic::NodeId,
    segs: &[&str],
) -> bool {
    let mut parents = semantic.expressions(node).skip(1);
    match segs {
        ["numpy"] => {
            matches!(parents.next(), Some(Expr::Attribute(a)) if a.attr.as_str() == "random")
                && matches!(parents.next(), Some(Expr::Attribute(a)) if a.attr.as_str() == "seed")
                && matches!(parents.next(), Some(Expr::Call(_)))
        }
        ["numpy", "random"] => {
            matches!(parents.next(), Some(Expr::Attribute(a)) if a.attr.as_str() == "seed")
                && matches!(parents.next(), Some(Expr::Call(_)))
        }
        ["numpy", "random", "seed"] => matches!(parents.next(), Some(Expr::Call(_))),
        _ => false,
    }
}
