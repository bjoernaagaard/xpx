use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skfolio/removed-in-skfolio",
    name: "removed-in-skfolio",
    pack: Pack::Skfolio,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Replace removed skfolio moment, split and uncertainty-set options.",
};

#[cfg(feature = "typed")]
use super::typed::{diagnostic, guarded, has_layout, keyword, origin, skfolio};
#[cfg(feature = "typed")]
use crate::checker::Checker;
#[cfg(feature = "typed")]
use ruff_diagnostics::{Edit, Fix};
#[cfg(feature = "typed")]
use ruff_python_ast::{ArgOrKeyword, ExprAttribute, ExprCall};
#[cfg(feature = "typed")]
use ruff_text_size::Ranged;

#[cfg(feature = "typed")]
pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    if skfolio(checker, &call.func).is_none() || guarded(checker, call) {
        return;
    }
    let args = &call.arguments;
    let (range, message, fix) = match name {
        "EWMu" | "EWCovariance" if keyword(call, "alpha").is_some() => (
            call.range(),
            "EWMu and EWCovariance raise TypeError for alpha in skfolio 1.0 and later. An alpha of 0.2 corresponds to a half_life of about 3.11 observations.",
            None,
        ),
        "WalkForward" => {
            let Some(old) = args.find_keyword("expend_train") else {
                return;
            };
            if args.find_positional(5).is_some()
                || keyword(call, "expand_train").is_some()
                || args.iter_source_order().any(ArgOrKeyword::is_variadic)
            {
                // Renaming here could introduce a duplicate argument.
                (
                    call.range(),
                    "WalkForward raises TypeError for expend_train. Use expand_train.",
                    None,
                )
            } else {
                let fix = old.arg.as_ref().map(|arg| {
                    Fix::unsafe_edit(Edit::range_replacement("expand_train".into(), arg.range()))
                });
                (
                    old.range(),
                    "WalkForward raises TypeError for expend_train. Use expand_train.",
                    fix,
                )
            }
        }
        "UncertaintySet" if keyword(call, "k").is_some() || keyword(call, "sigma").is_some() => {
            let fix = if has_layout(checker, args.range())
                || args.iter_source_order().any(ArgOrKeyword::is_variadic)
                || (args.find_positional(0).is_some() && keyword(call, "k").is_some())
                || (args.find_positional(1).is_some() && keyword(call, "sigma").is_some())
                || keyword(call, "norm").is_none()
                || keyword(call, "radius").is_some()
                || keyword(call, "geometry").is_some()
            {
                None
            } else {
                let mut edits = args.keywords.iter().filter_map(|kw| {
                    let arg = kw.arg.as_ref()?;
                    let target = match arg.as_str() {
                        "k" => "radius",
                        "sigma" => "geometry",
                        _ => return None,
                    };
                    Some(Edit::range_replacement(target.into(), arg.range()))
                });
                edits.next().map(|first| Fix::unsafe_edits(first, edits))
            };
            (
                call.range(),
                "UncertaintySet raises TypeError for k or sigma. Pass radius, geometry and norm.",
                fix,
            )
        }
        _ => return,
    };
    let mut report = diagnostic(checker, &RULE, range, message, &call.func);
    report.fix = fix;
    checker.emit(report);
}

#[cfg(feature = "typed")]
pub fn check_attribute<'a>(checker: &mut Checker<'a>, attr: &'a ExprAttribute) {
    let Some(call) = origin(checker, &attr.value) else {
        return;
    };
    if skfolio(checker, &call.func) != Some("UncertaintySet") || guarded(checker, attr) {
        return;
    }
    let target = if attr.attr.as_str() == "k" {
        "radius"
    } else {
        "geometry"
    };
    let mut report = diagnostic(
        checker,
        &RULE,
        attr.range(),
        "UncertaintySet raises AttributeError for k or sigma. Read radius and geometry and account for the set norm.",
        &call.func,
    );
    report.fix = Some(Fix::unsafe_edit(Edit::range_replacement(
        target.into(),
        attr.attr.range(),
    )));
    checker.emit(report);
}
