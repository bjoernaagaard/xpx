use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::{append_non_generator_argument, has_comment_or_continuation};
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::has_keyword_unpacking;

pub static RULE: RuleMeta = RuleMeta {
    id: "optbinning/scorecard-scaling-config",
    name: "scorecard-scaling-config",
    pack: Pack::Optbinning,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Configure optbinning Scorecard with a valid scaling_method and scaling_method_params.",
};

const DEFAULT_PDO_PARAMS: &str = "{\"pdo\": 20, \"odds\": 50, \"scorecard_points\": 600}";
const DEFAULT_MIN_MAX_PARAMS: &str = "{\"min\": 300, \"max\": 850}";

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let args = &call.arguments;
    let has_dict_splat = has_keyword_unpacking(args);
    let method_kw = args.find_keyword("scaling_method");
    let params_kw = args.find_keyword("scaling_method_params");
    let has_non_none_method = method_kw.is_some_and(|kw| !kw.value.is_none_literal_expr());
    let has_non_none_params = params_kw.is_some_and(|kw| !kw.value.is_none_literal_expr());

    if let Some(kw) = method_kw
        && let Expr::StringLiteral(lit) = &kw.value
        && !matches!(lit.value.to_str(), "pdo_odds" | "min_max")
    {
        let method = checker.slice(&kw.value);
        let fix = (!checker.indexer().comment_ranges().intersects(kw.range())).then(|| {
            Fix::unsafe_edit(Edit::range_replacement(
                "\"pdo_odds\"".to_owned(),
                kw.value.range(),
            ))
        });
        checker.report_full(
            &RULE,
            RULE.severity,
            call.range(),
            format!(
                "Scorecard(scaling_method={method}) raises ValueError. Allowed scaling_method values are \"pdo_odds\" (note the \"o\") and \"min_max\"."
            ),
            fix,
        );
    }

    if has_non_none_method && !has_dict_splat && !has_non_none_params {
        let default_params = if method_kw.is_some_and(
            |kw| matches!(&kw.value, Expr::StringLiteral(lit) if lit.value.to_str() == "min_max"),
        ) {
            DEFAULT_MIN_MAX_PARAMS
        } else {
            DEFAULT_PDO_PARAMS
        };
        let fix = build_params_fix(checker, call, params_kw, default_params);
        checker.report_full(
            &RULE,
            RULE.severity,
            call.range(),
            "Scorecard with scaling_method requires scaling_method_params (a dict with pdo/odds/scorecard_points for \"pdo_odds\", or min/max for \"min_max\"); omitting it raises ValueError at fit time.",
            fix,
        );
    }

    if let Some(round_kw) = args.find_keyword("rounding")
        && matches!(&round_kw.value, Expr::BooleanLiteral(b) if b.value)
        && !has_dict_splat
        && !has_non_none_method
    {
        let fix = build_rounding_fix(checker, call, method_kw, params_kw, has_non_none_params);
        checker.report_full(
            &RULE,
            RULE.severity,
            call.range(),
            "Scorecard(rounding=True) raises ValueError unless scaling_method is also set (\"pdo_odds\" or \"min_max\").",
            fix,
        );
    }
}

fn build_params_fix(
    checker: &Checker<'_>,
    call: &ExprCall,
    params_kw: Option<&ruff_python_ast::Keyword>,
    default_params: &str,
) -> Option<Fix> {
    if let Some(kw) = params_kw {
        return (!checker.indexer().comment_ranges().intersects(kw.range())).then(|| {
            Fix::unsafe_edit(Edit::range_replacement(
                default_params.to_owned(),
                kw.value.range(),
            ))
        });
    }
    if has_comment_or_continuation(checker, call.arguments.range()) {
        return None;
    }
    let edit = append_non_generator_argument(
        checker,
        &call.arguments,
        &format!("scaling_method_params={default_params}"),
    )?;
    Some(Fix::unsafe_edit(edit))
}

fn build_rounding_fix(
    checker: &Checker<'_>,
    call: &ExprCall,
    method_kw: Option<&ruff_python_ast::Keyword>,
    params_kw: Option<&ruff_python_ast::Keyword>,
    has_non_none_params: bool,
) -> Option<Fix> {
    if has_comment_or_continuation(checker, call.arguments.range()) {
        return None;
    }
    let mut edits = Vec::new();
    let mut to_append = Vec::new();

    if let Some(kw) = method_kw {
        edits.push(Edit::range_replacement(
            "\"pdo_odds\"".to_owned(),
            kw.value.range(),
        ));
    } else {
        to_append.push("scaling_method=\"pdo_odds\"".to_owned());
    }

    if !has_non_none_params {
        if let Some(kw) = params_kw {
            edits.push(Edit::range_replacement(
                DEFAULT_PDO_PARAMS.to_owned(),
                kw.value.range(),
            ));
        } else {
            to_append.push(format!("scaling_method_params={DEFAULT_PDO_PARAMS}"));
        }
    }

    if !to_append.is_empty() {
        let joined = to_append.join(", ");
        edits.push(append_non_generator_argument(
            checker,
            &call.arguments,
            &joined,
        )?);
    }
    let mut iter = edits.into_iter();
    let first = iter.next()?;
    Some(Fix::unsafe_edits(first, iter))
}
