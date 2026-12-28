use super::{cv_function, group_splitter, has_call, has_unpacking, member, method};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, helpers::any_over_body};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/metadata-routing",
    name: "metadata-routing",
    pack: Pack::Sklearn,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Match metadata requests and cross-validation arguments to routing settings.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    let request = matches!(
        method(call),
        Some(
            "set_fit_request"
                | "set_partial_fit_request"
                | "set_score_request"
                | "set_predict_request"
                | "set_predict_proba_request"
                | "set_predict_log_proba_request"
                | "set_decision_function_request"
                | "set_transform_request"
                | "set_fit_transform_request"
                | "set_inverse_transform_request"
                | "set_split_request"
        )
    );
    let transform = args
        .find_keyword("transform_input")
        .is_some_and(|k| !k.value.is_none_literal_expr())
        && member(checker, &call.func, "pipeline") == Some("Pipeline");
    let prefixed = method(call) == Some("fit")
        && args
            .keywords
            .iter()
            .filter_map(|k| k.arg.as_deref())
            .any(|name| {
                name.starts_with(|c: char| c.is_ascii_alphabetic())
                    && name
                        .split_once("__")
                        .is_some_and(|(_, key)| !key.is_empty())
            });
    let groups = args
        .find_keyword("groups")
        .filter(|k| !k.value.is_none_literal_expr());
    let params = args.find_keyword("params");
    let cv = (groups.is_some() || params.is_some()) && cv_function(checker, call);
    if !(request || transform || prefixed || cv) {
        return;
    }
    let routed = has_call(checker.module_body(), |c| {
        c.arguments
            .find_keyword("enable_metadata_routing")
            .is_some_and(|k| !matches!(&k.value,Expr::BooleanLiteral(b) if !b.value))
    });
    if !routed {
        if request || transform {
            checker.report(
                &RULE,
                call.range(),
                "Metadata requests and Pipeline transform_input require routing. Call sklearn.set_config(enable_metadata_routing=True) first.",
            );
        }
        return;
    }
    if prefixed {
        checker.report(
            &RULE,
            call.range(),
            "With routing enabled, pass plain metadata names to fit and call set_fit_request on the receiving step.",
        );
    }
    if !cv {
        return;
    }
    if let Some(group) = groups {
        let fix = (params.is_none()
            && !has_unpacking(call)
            && !checker.indexer().comment_ranges().intersects(group.range())
            && !matches!(
                group.value,
                Expr::Named(_) | Expr::Yield(_) | Expr::YieldFrom(_)
            ))
        .then(|| {
            Fix::unsafe_edit(Edit::range_replacement(
                format!(r#"params={{"groups": {}}}"#, checker.slice(&group.value)),
                group.range(),
            ))
        });
        checker.report_full(
            &RULE,
            RULE.severity,
            call.range(),
            "With routing enabled, pass groups inside params instead of the groups keyword.",
            fix,
        );
    }
    if let Some(params) = params
        && needs_request(checker, call, &params.value)
    {
        checker.report(
            &RULE,
            call.range(),
            "No estimator requested this metadata. Use set_fit_request and set_score_request for the supplied params.",
        );
    }
}

fn needs_request(checker: &Checker<'_>, call: &ExprCall, params: &Expr) -> bool {
    if params.is_none_literal_expr() {
        return false;
    }
    if let Expr::Dict(d) = params {
        if d.items.is_empty() {
            return false;
        }
        if let [item] = d.items.as_slice()
            && matches!(&item.key,Some(Expr::StringLiteral(s)) if s.value.to_str()=="groups")
            && call
                .arguments
                .find_keyword("cv")
                .is_some_and(|k| group_splitter(checker, &k.value))
        {
            return false;
        }
    }
    let body = checker
        .semantic()
        .current_statements()
        .find_map(|s| s.as_function_def_stmt())
        .map_or_else(|| checker.module_body(), |f| &f.body);
    !any_over_body(body, |e| {
        let name = match e {
            Expr::Attribute(a) => a.attr.as_str(),
            Expr::Name(n) => n.id.as_str(),
            _ => return false,
        };
        name.starts_with("set_") && name.ends_with("_request")
    })
}
