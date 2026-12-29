use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/class-weight-balanced-uncalibrated",
    name: "class-weight-balanced-uncalibrated",
    pack: Pack::Sklearn,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Calibrate class-weighted predictions before probability scoring.",
};

#[cfg(feature = "typed")]
pub use typed::check;

#[cfg(feature = "typed")]
mod typed {
    use super::super::{following, has_call, member, method, string};
    use super::RULE;
    use crate::checker::Checker;
    use crate::diagnostic::IMPORT_ALIAS_ISOLATION_GROUP;
    use crate::edits::{ImportTarget, resolve_or_import};
    use ruff_diagnostics::{Edit, Fix, IsolationLevel};
    use ruff_python_ast::{Expr, ExprCall, Stmt};
    use ruff_text_size::Ranged;

    pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
        if method(call) == Some("predict_proba") {
            assigned_prediction(checker, call);
        } else if probability_metric(checker, call) {
            for arg in prediction_arguments(call) {
                if let Expr::Call(prediction) = unsliced(arg)
                    && let Expr::Attribute(attr) = &*prediction.func
                    && attr.attr.as_str() == "predict_proba"
                {
                    let message = "$EST uses class_weight to reweight class priors, which distorts predicted probabilities under $F unless recalibrated on held-out rows. Fit without class_weight and tune the decision threshold, or wrap the classifier in CalibratedClassifierCV or VennAbersCalibrator.".replace("$F", checker.slice(&*call.func));
                    if report(checker, &attr.value, call.range(), &message, false) {
                        break;
                    }
                }
            }
        } else if matches!(
            member(checker, &call.func, "model_selection"),
            Some("cross_val_score" | "cross_validate")
        ) && matches!(
            call.arguments.find_keyword("scoring").and_then(string),
            Some("neg_log_loss" | "neg_brier_score")
        ) && let Some(model) = call.arguments.find_argument_value("estimator", 0)
        {
            report(
                checker,
                model,
                call.range(),
                "$EST uses class_weight to reweight class priors, which distorts predicted probabilities under probability scoring unless recalibrated. Fit without class_weight and tune the decision threshold, or wrap the classifier in CalibratedClassifierCV or VennAbersCalibrator.",
                true,
            );
        }
    }

    fn prediction_arguments(call: &ExprCall) -> impl Iterator<Item = &Expr> {
        call.arguments
            .args
            .iter()
            .chain(call.arguments.keywords.iter().filter_map(|kw| {
                matches!(kw.arg.as_deref(), Some("y_pred" | "y_proba" | "y_prob"))
                    .then_some(&kw.value)
            }))
    }

    fn probability_metric(checker: &Checker<'_>, call: &ExprCall) -> bool {
        matches!(
            member(checker, &call.func, "metrics"),
            Some("log_loss" | "brier_score_loss")
        )
    }

    fn unsliced(expr: &Expr) -> &Expr {
        expr.as_subscript_expr().map_or(expr, |sub| &sub.value)
    }

    fn assigned_prediction<'a>(checker: &mut Checker<'a>, prediction: &'a ExprCall) {
        let Stmt::Assign(assign) = checker.semantic().current_statement() else {
            return;
        };
        let [Expr::Name(target)] = assign.targets.as_slice() else {
            return;
        };
        if unsliced(&assign.value).range() != prediction.range() {
            return;
        }
        let Some(facts) = checker.facts() else { return };
        let reaches_assignment = |arg: &Expr| {
            let Expr::Name(name) = unsliced(arg) else {
                return false;
            };
            if name.id != target.id {
                return false;
            }
            let Some(defs) = facts.local_definitions(name) else {
                return false;
            };
            let [def] = defs.as_slice() else { return false };
            facts
                .definition_value(*def)
                .is_some_and(|rhs| rhs.range() == assign.value.range())
        };
        let used = has_call(following(checker), |metric| {
            probability_metric(checker, metric)
                && prediction_arguments(metric).any(reaches_assignment)
        });
        if used && let Expr::Attribute(attr) = &*prediction.func {
            let message = "$EST uses class_weight to reweight class priors, so $V holds distorted probabilities for proper scoring rules (log_loss, brier_score_loss) unless recalibrated. Fit without class_weight and tune the decision threshold, or wrap the classifier in CalibratedClassifierCV or VennAbersCalibrator.".replace("$V", target.id.as_str());
            report(checker, &attr.value, assign.range(), &message, false);
        }
    }

    fn report<'a>(
        checker: &mut Checker<'a>,
        model: &'a Expr,
        range: ruff_text_size::TextRange,
        message: &str,
        cv: bool,
    ) -> bool {
        let Some(facts) = checker.facts() else {
            return false;
        };
        let Some(mut ctor) = facts.unchanged_estimator_call(model) else {
            return false;
        };
        if let Expr::Attribute(attr) = &*ctor.func
            && attr.attr.as_str() == "fit"
        {
            if cv {
                return false;
            }
            let Expr::Call(init) = &*attr.value else {
                return false;
            };
            ctor = init;
        }
        let evidence = if lightgbm_classifier(checker, ctor) {
            facts.instance_evidence(model, "lightgbm", |module, name| {
                module == "lightgbm.sklearn" && name == "LGBMClassifier"
            })
        } else if weighted_classifier(checker, ctor) {
            facts.instance_evidence(model, "sklearn", |_, _| true)
        } else {
            None
        };
        let Some(evidence) = evidence else {
            return false;
        };
        let mut diagnostic =
            checker.diagnostic(&RULE, range, message.replace("$EST", checker.slice(model)));
        diagnostic.evidence.push(evidence);
        diagnostic.fix = calibrate(checker, ctor);
        checker.emit(diagnostic);
        true
    }

    fn lightgbm_classifier(checker: &Checker<'_>, ctor: &ExprCall) -> bool {
        has_weights(ctor)
            && crate::rules::lightgbm::is_lightgbm_symbol(checker, &ctor.func, "LGBMClassifier")
    }

    fn weighted_classifier(checker: &Checker<'_>, ctor: &ExprCall) -> bool {
        if !checker.resolves_unambiguously_to_module(&ctor.func, "sklearn") {
            return false;
        }
        if matches!(
            member(checker, &ctor.func, "pipeline"),
            Some("Pipeline" | "make_pipeline")
        ) {
            let mut weighted = false;
            let calibrated = super::super::any_arg(ctor, |expr| {
                let Expr::Call(step) = expr else { return false };
                if has_weights(step)
                    && (checker.resolves_unambiguously_to_module(&step.func, "sklearn")
                        || lightgbm_classifier(checker, step))
                    && checker
                        .facts()
                        .is_some_and(|facts| facts.is_known_callable(&step.func))
                {
                    weighted = true;
                }
                matches!(
                    super::super::called(step),
                    Some("CalibratedClassifierCV" | "VennAbersCalibrator" | "TopLabelCalibrator")
                ) || member(checker, &step.func, "calibration") == Some("CalibratedClassifierCV")
            });
            weighted && !calibrated
        } else {
            has_weights(ctor)
                && member(checker, &ctor.func, "calibration") != Some("CalibratedClassifierCV")
        }
    }

    fn has_weights(ctor: &ExprCall) -> bool {
        ctor.arguments
            .find_keyword("class_weight")
            .is_some_and(|kw| {
                kw.value.is_dict_expr()
                    || matches!(string(kw), Some("balanced" | "balanced_subsample"))
            })
    }

    fn calibrate(checker: &Checker<'_>, ctor: &ExprCall) -> Option<Fix> {
        let (name, import) = resolve_or_import(
            checker,
            ImportTarget::Member {
                module: "sklearn.calibration",
                member: "CalibratedClassifierCV",
            },
            ctor.start(),
        )?;
        let edit = Edit::range_replacement(
            format!("{name}({}, cv=5)", checker.slice(ctor)),
            ctor.range(),
        );
        Some(
            Fix::unsafe_edits(edit, import)
                .isolate(IsolationLevel::Group(IMPORT_ALIAS_ISOLATION_GROUP)),
        )
    }
}
