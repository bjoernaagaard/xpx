use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::last_identifier;
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{
    Expr, ExprAttribute, ExprCall, helpers::any_over_expr, token::parenthesized_range,
};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "sklearn/fit-on-test",
    name: "fit-on-test",
    pack: Pack::Sklearn,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Fit models and preprocessing steps only on training rows.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, method: &'a ExprAttribute) {
    let Some(x) = call.arguments.find_positional(0) else {
        return;
    };
    let name = method.attr.as_str();
    if !held_out(checker, x, name) {
        return;
    }
    let step = &*method.value;
    match name {
        "fit" if call.arguments.find_positional(1).is_some() => {
            let input = checker.slice(x).to_ascii_lowercase();
            if !["_and_", "_all", "full", "combined"].iter().any(|part| input.contains(part))
                && !checker.slice(step).to_ascii_lowercase().contains("permutation") {
                checker.report(
                    &RULE,
                    call.range(),
                    "Fitting on test rows invalidates the test score. Fit the model on the training rows.",
                );
            }
        }
        "fit" if call.arguments.len() == 1 && !label_step(checker, step, call) => {
            checker.report_full(
                &RULE,
                Severity::Warning,
                call.range(),
                "Fitting on test data can change the scale or encoding. Fit on training data and call transform on test rows.",
                None,
            );
        }
        "partial_fit" => checker.report(
            &RULE,
            call.range(),
            "partial_fit trains the model on these held-out rows. Call partial_fit only on training rows.",
        ),
        "fit_transform" => transform(checker, call, method, x),
        _ => {}
    }
}

fn held_out(checker: &Checker<'_>, x: &Expr, method: &str) -> bool {
    let text = checker.slice(x).to_ascii_lowercase();
    let mut words = text.split(|c: char| !c.is_ascii_alphabetic());
    if !words.clone().any(|word| word == "test")
        && (method == "fit" || !(words.any(|word| word == "holdout") || validation_name(&text)))
    {
        return false;
    }
    !["train", "concat", "append", "stack"]
        .iter()
        .any(|name| text.contains(name))
        && !any_over_expr(x, |expr| match expr {
            Expr::StringLiteral(s) => s.value.to_str().to_ascii_lowercase().contains("test"),
            Expr::Subscript(s) => last_identifier(&s.value) == Some("r_"),
            _ => false,
        })
}

fn validation_name(text: &str) -> bool {
    text.match_indices("val").any(|(i, _)| {
        let before = &text[..i];
        let word = text[i..].split(|c: char| !c.is_ascii_alphabetic()).next();
        matches!(word, Some("val" | "valid" | "validation"))
            && (before.is_empty()
                || ["x_", "y_", "df_", "data_"].iter().any(|prefix| {
                    before
                        .strip_suffix(prefix)
                        .is_some_and(|head| !head.ends_with(|c: char| c.is_ascii_alphabetic()))
                }))
    })
}

fn constructor<'a>(checker: &Checker<'a>, step: &'a Expr) -> Option<&'a str> {
    let call = step.as_call_expr()?;
    if let Some(name) = super::member(checker, &call.func, "preprocessing") {
        return Some(name);
    }
    last_identifier(&call.func)
}

fn label_step<'a>(checker: &Checker<'a>, step: &'a Expr, call: &ExprCall) -> bool {
    let binarizer = |e: &'a Expr| {
        matches!(
            constructor(checker, e),
            Some("LabelBinarizer" | "MultiLabelBinarizer")
        )
    };
    binarizer(step)
        || checker.all_assignments_match(step, binarizer)
        || (constructor(checker, step) == Some("LabelEncoder")
            && matches!(checker.semantic().current_expression_parent(),Some(Expr::Call(parent)) if parent.func.range()!=call.range()))
}

fn transform<'a>(
    checker: &mut Checker<'a>,
    call: &'a ExprCall,
    method: &'a ExprAttribute,
    x: &Expr,
) {
    let step = &*method.value;
    let supervised = call.arguments.len() > 1;
    let text = checker.slice(step).to_ascii_lowercase();
    let relevant = if supervised {
        matches!(text.as_str(), "enc" | "te")
            || ["encod", "select", "kbest", "rfe"]
                .iter()
                .any(|s| text.contains(s))
    } else if step.is_call_expr() {
        constructor(checker, step).is_some_and(|name| {
            [
                "Scaler",
                "Imputer",
                "Encoder",
                "Vectorizer",
                "QuantileTransformer",
                "PowerTransformer",
                "KBinsDiscretizer",
            ]
            .iter()
            .any(|suffix| name.ends_with(suffix))
        }) && !label_step(checker, step, call)
    } else {
        matches!(
            text.as_str(),
            "sc" | "ss" | "st" | "si" | "simp" | "le" | "lbl" | "enc" | "ohe" | "tf" | "cv"
        ) || ["scal", "imput", "encod", "tfidf", "vectori"]
            .iter()
            .any(|s| text.contains(s))
    };
    if !relevant {
        return;
    }
    let rename = || Edit::range_replacement("transform".into(), method.attr.range());
    let fix = if step.is_call_expr() {
        None
    } else if !supervised {
        Some(Fix::unsafe_edit(rename()))
    } else if checker
        .indexer()
        .comment_ranges()
        .intersects(call.arguments.range())
    {
        None
    } else {
        let arg = parenthesized_range(x.into(), (&call.arguments).into(), checker.tokens())
            .unwrap_or_else(|| x.range());
        let args =
            Edit::range_replacement(format!("({})", checker.slice(arg)), call.arguments.range());
        Some(Fix::unsafe_edits(rename(), [args]))
    };
    let message = if supervised {
        "fit_transform learns from held-out rows and labels. Call transform on the step fitted on training data."
    } else {
        "fit_transform learns a new scale or encoding from held-out rows. Call transform on the step fitted on training data."
    };
    checker.report_full(&RULE, Severity::Warning, call.range(), message, fix);
}
