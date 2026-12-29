use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "lightgbm/deprecated-eval-set",
    name: "deprecated-eval-set",
    pack: Pack::Lightgbm,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Replace deprecated LightGBM eval_set with eval_X and eval_y.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::super::{estimator_evidence, targets_api};
    use super::RULE;
    use crate::checker::Checker;
    use crate::diagnostic::Fact;
    use ruff_diagnostics::{Edit, Fix};
    use ruff_python_ast::{ArgOrKeyword, Expr, ExprCall, Keyword};
    use ruff_text_size::Ranged;

    pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
        let args = &call.arguments;
        let keyword = args
            .find_keyword("eval_set")
            .filter(|kw| !kw.value.is_none_literal_expr());
        if keyword.is_none() && args.args.len() < 5 {
            return;
        }
        let Some(method) = call.func.as_attribute_expr() else {
            return;
        };
        let Some(evidence) = estimator_evidence(checker, &method.value) else {
            return;
        };
        // Unlike a removal, the migration requires the new API on the
        // declared minimum release. PEP 440 starts 4.7.* at 4.7.dev0.
        let floor = pep440_rs::Version::new([4, 7]).with_dev(Some(0));
        if !targets_api(checker, call, 7)
            || checker.library_floor_satisfies("lightgbm", &floor) == Some(false)
        {
            return;
        }
        let mut diagnostic = if let Some(kw) = keyword {
            let fix = replacement(checker, call, kw);
            let range = if fix.is_some() {
                kw.range()
            } else {
                call.range()
            };
            let mut diagnostic = checker.diagnostic(&RULE, range, "LightGBM 4.7 deprecated eval_set on estimator fit(). Pass both eval_X and eval_y, using parallel tuples for multiple validation sets.");
            diagnostic.fix = fix;
            diagnostic
        } else {
            let Fact::Type(proof) = &evidence.fact else {
                return;
            };
            let [class] = proof.matched_fqns.as_slice() else {
                return;
            };
            let index = if matches!(class.name.as_str(), "LGBMClassifier" | "LGBMRegressor") {
                4
            } else {
                5
            };
            if args.args.iter().any(Expr::is_starred_expr)
                || args
                    .find_positional(index)
                    .is_none_or(Expr::is_none_literal_expr)
            {
                return;
            }
            checker.diagnostic(&RULE, call.range(), "LightGBM 4.7 deprecated the positional eval_set argument on estimator fit(). Use eval_X and eval_y by keyword.")
        };
        diagnostic.evidence.push(evidence);
        checker.emit(diagnostic);
    }

    fn replacement(checker: &Checker<'_>, call: &ExprCall, kw: &Keyword) -> Option<Fix> {
        let args = &call.arguments;
        let [Expr::Tuple(pair)] = kw.value.as_list_expr()?.elts.as_slice() else {
            return None;
        };
        let [x @ Expr::Name(_), y @ Expr::Name(_)] = pair.elts.as_slice() else {
            return None;
        };
        if args.args.len() >= 5
            || args.iter_source_order().any(ArgOrKeyword::is_variadic)
            || args.find_keyword("eval_X").is_some()
            || args.find_keyword("eval_y").is_some()
            || checker.indexer().comment_ranges().intersects(kw.range())
        {
            return None;
        }
        let text = format!(
            "eval_X=({},), eval_y=({},)",
            checker.slice(x),
            checker.slice(y)
        );
        Some(Fix::unsafe_edit(Edit::range_replacement(text, kw.range())))
    }
}
