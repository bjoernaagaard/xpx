use super::{category_member, function_name};
use crate::checker::Checker;
use crate::edits::ensure_from_import;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{
    Expr, ExprCall, Stmt,
    helpers::any_over_body,
    traversal::{self, EnclosingSuite},
};
use ruff_python_semantic::Imported;
use ruff_python_trivia::indentation_at_offset;
use ruff_text_size::Ranged;
use ruff_text_size::TextRange;

pub static RULE: RuleMeta = RuleMeta {
    id: "category_encoders/encode-before-split",
    name: "encode-before-split",
    pack: Pack::CategoryEncoders,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Fit target encoders within each training split.",
};

const CV: &str = "TargetEncoder saw the validation labels. Put it and the estimator in a pipeline so each fold fits its own encoder.";
const SPLIT: &str = "TargetEncoder saw the test labels. Split first, fit_transform the training rows and transform the test rows.";

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let Expr::Attribute(method) = &*call.func else {
        return;
    };
    let Expr::Call(encoder) = &*method.value else {
        return;
    };
    // Qualified TargetEncoder calls are covered by the sklearn pack.
    if !encoder.func.is_name_expr()
        || category_member(checker, &encoder.func) != Some("TargetEncoder")
        || call.arguments.args.len() != 2
        || !call.arguments.keywords.is_empty()
    {
        return;
    }
    if let Some(Expr::Call(cv)) = checker.semantic().current_expression_parent()
        && is_cv(cv)
        && cv
            .arguments
            .find_positional(1)
            .is_some_and(|x| x.range() == call.range())
    {
        let fix = pipeline(checker, cv, encoder, &call.arguments.args[0], None);
        checker.report_full(&RULE, RULE.severity, cv.range(), CV, fix);
        return;
    }
    let stmt = checker.semantic().current_statement();
    let Stmt::Assign(assign) = stmt else { return };
    let [target] = assign.targets.as_slice() else {
        return;
    };
    if assign.value.range() != call.range() {
        return;
    }
    let Expr::Name(var) = (match target {
        Expr::Subscript(sub) => &*sub.value,
        other => other,
    }) else {
        return;
    };
    if matches!(
        var.id.split('_').next(),
        Some("y" | "Y" | "target" | "targets" | "label" | "labels")
    ) {
        return;
    }
    let suite = match checker.semantic().current_statement_parent() {
        Some(parent) => traversal::suite(stmt, parent),
        None => EnclosingSuite::new(checker.module_body(), stmt.into()),
    };
    let Some(suite) = suite else { return };
    let uses_var = |expr: &Expr| matches!(expr,Expr::Name(n) if n.id==var.id);
    let subsequent = suite.next_siblings();
    let split = any_over_body(subsequent, |expr| {
        matches!(expr,Expr::Call(c) if
        matches!(&*c.func,Expr::Name(n) if n.id=="train_test_split") && c.arguments.args.iter().any(uses_var))
    });
    let cv = target.is_name_expr()
        && any_over_body(subsequent, |expr| {
            matches!(expr,Expr::Call(c) if
        is_cv(c) && c.arguments.find_positional(1).is_some_and(uses_var))
        });
    if !split && !cv {
        return;
    }
    let fix = target
        .is_name_expr()
        .then(|| {
            let next = suite.next_sibling()?;
            let binding = checker
                .semantic()
                .current_scope()
                .get_all(var.id.as_str())
                .find(|&id| checker.semantic().binding(id).range() == var.range())?;
            if checker.semantic().binding(binding).references.len() != 1 {
                return None;
            }
            adjacent_fix(checker, stmt, next, encoder, call, var.id.as_str())
        })
        .flatten();
    checker.report_full(
        &RULE,
        RULE.severity,
        stmt.range(),
        if split { SPLIT } else { CV },
        fix,
    );
}

fn is_cv(call: &ExprCall) -> bool {
    matches!(
        function_name(&call.func),
        Some(
            "cross_val_score"
                | "cross_validate"
                | "cross_val_predict"
                | "learning_curve"
                | "validation_curve"
                | "permutation_test_score"
        )
    )
}

fn adjacent_fix(
    checker: &Checker<'_>,
    stmt: &Stmt,
    next: &Stmt,
    encoder: &ExprCall,
    fit: &ExprCall,
    var: &str,
) -> Option<Fix> {
    let indent = indentation_at_offset(stmt.start(), checker.source())?;
    if indentation_at_offset(next.start(), checker.source())? != indent {
        return None;
    }
    let removal = TextRange::new(stmt.start(), next.start());
    if checker.indexer().comment_ranges().intersects(removal) {
        return None;
    }
    let call = match next {
        Stmt::Assign(a) => a.value.as_call_expr()?,
        Stmt::Expr(e) => e.value.as_call_expr()?,
        _ => return None,
    };
    let x = fit.arguments.find_positional(0)?;
    let y = fit.arguments.find_positional(1)?;
    if !x.is_name_expr() || !y.is_name_expr() {
        return None;
    }
    if is_cv(call) && checker.slice(call.arguments.find_positional(1)?) == var {
        return pipeline(
            checker,
            call,
            encoder,
            x,
            Some(Edit::range_deletion(removal)),
        );
    }
    let Stmt::Assign(split) = next else {
        return None;
    };
    let [Expr::Tuple(out)] = split.targets.as_slice() else {
        return None;
    };
    let [train, test, labels, _] = out.elts.as_slice() else {
        return None;
    };
    let [features, target] = &*call.arguments.args else {
        return None;
    };
    if !matches!(&*call.func,Expr::Name(n) if n.id=="train_test_split")
        || checker.slice(features) != var
        || checker.slice(target) != checker.slice(y)
        || !out.elts.iter().all(Expr::is_name_expr)
        || !checker.semantic().is_available("encoder")
    {
        return None;
    }
    let (train, test, labels) = (
        checker.slice(train),
        checker.slice(test),
        checker.slice(labels),
    );
    let nl = checker.stylist().line_ending().as_str();
    let post = format!(
        "{nl}{indent}encoder = {}{nl}{indent}{train} = encoder.fit_transform({train}, {labels}){nl}{indent}{test} = encoder.transform({test})",
        checker.slice(encoder)
    );
    Some(Fix::unsafe_edits(
        Edit::range_deletion(removal),
        [
            Edit::range_replacement(checker.slice(x).into(), features.range()),
            Edit::insertion(post, next.end()),
        ],
    ))
}

fn pipeline(
    checker: &Checker<'_>,
    cv: &ExprCall,
    encoder: &ExprCall,
    x: &Expr,
    remove: Option<Edit>,
) -> Option<Fix> {
    let model = cv.arguments.find_positional(0)?;
    let features = cv.arguments.find_positional(1)?;
    if !x.is_name_expr() || model.is_generator_expr() {
        return None;
    }
    let import = ensure_from_import(checker, "sklearn.pipeline", "make_pipeline");
    if import.is_some() {
        if !checker.semantic().is_available("make_pipeline") {
            return None;
        }
    } else {
        let bid = checker
            .semantic()
            .lookup_symbol("make_pipeline")
            .binding_id()?;
        let imp = checker.semantic().binding(bid).as_any_import()?;
        if imp.qualified_name().segments() != ["sklearn", "pipeline", "make_pipeline"] {
            return None;
        }
    }
    let pipe = format!(
        "make_pipeline({}, {})",
        checker.slice(encoder),
        checker.slice(model)
    );
    Some(Fix::unsafe_edits(
        Edit::range_replacement(pipe, model.range()),
        [Edit::range_replacement(
            checker.slice(x).into(),
            features.range(),
        )]
        .into_iter()
        .chain(import)
        .chain(remove),
    ))
}
