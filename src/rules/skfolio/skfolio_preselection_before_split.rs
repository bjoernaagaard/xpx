use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "skfolio/skfolio-preselection-before-split",
    name: "skfolio-preselection-before-split",
    pack: Pack::Skfolio,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Fit asset selectors on training data, not the full return history.",
};

#[cfg(feature = "typed")]
use super::typed::{diagnostic, evidence, has_layout, member, origin, skfolio};
#[cfg(feature = "typed")]
use crate::{
    checker::Checker,
    edits::{ImportTarget, resolve_or_import},
    rules::arch::own_line_indentation,
};
#[cfg(feature = "typed")]
use ruff_diagnostics::{Edit, Fix};
#[cfg(feature = "typed")]
use ruff_python_ast::{Expr, ExprCall, Stmt};
#[cfg(feature = "typed")]
use ruff_text_size::Ranged;

#[cfg(feature = "typed")]
pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, index: usize) {
    let Some(data) = call.arguments.find_argument_value("X", index) else {
        return;
    };
    let Some(transform) = origin(checker, data) else {
        return;
    };
    let Some(method) = transform.func.as_attribute_expr() else {
        return;
    };
    let Some(selector) = method.value.as_call_expr() else {
        return;
    };
    if method.attr.as_str() != "fit_transform"
        || !matches!(
            skfolio(checker, &selector.func),
            Some(
                "DropCorrelated"
                    | "DropZeroVariance"
                    | "SelectKExtremes"
                    | "SelectNonDominated"
                    | "SelectComplete"
                    | "SelectNonExpiring"
            )
        )
        || member(
            checker,
            &call.func,
            if index == 0 { "sklearn" } else { "skfolio" },
        )
        .is_none()
    {
        return;
    }
    let mut report = diagnostic(
        checker,
        &RULE,
        call.range(),
        "Fitting skfolio preselection on all returns leaks test data. Selection chose B with all 6 rows and A with the 3 training rows. Fit the selector per training split or put it in the cross-validation pipeline.",
        &selector.func,
    );
    report.evidence.push(evidence(checker, &call.func));
    report.fix = after_split(checker, call, data, transform, index);
    checker.emit(report);
}

#[cfg(feature = "typed")]
fn after_split(
    checker: &Checker<'_>,
    call: &ExprCall,
    data: &Expr,
    transform: &ExprCall,
    index: usize,
) -> Option<Fix> {
    let [Expr::Name(input)] = transform.arguments.args.as_ref() else {
        return None;
    };
    if transform.arguments.len() != 1 || has_layout(checker, transform.range()) {
        return None;
    }
    let mut selector = checker.slice(&*transform.func.as_attribute_expr()?.value);
    if selector.contains(['\n', '\r']) {
        // A multiline attribute chain may rely on parentheses outside its AST range.
        return None;
    }
    let mut edits = Vec::new();
    let stmt = checker.semantic().current_statement();
    if let Expr::Name(name) = data {
        let sem = checker.semantic();
        if sem.binding(sem.only_binding(name)?).references.len() != 1 {
            return None;
        }
        // Keep construction at the original assignment. Only defer fitting;
        // never move the selector across a possible change to its input.
        let prior = sem.binding(sem.only_binding(name)?).statement(sem)?;
        let source = sem.only_binding(input)?;
        if !matches!(prior,Stmt::Assign(a) if a.targets.len()==1 && a.value.range()==transform.range())
            || sem.lookup_symbol(&input.id).binding_id() != Some(source)
            || sem.binding(source).references().any(|id| {
                let at = sem.reference(id).start();
                at >= transform.end() && at < call.start()
            })
        {
            return None;
        }
        edits.push(Edit::range_replacement(selector.into(), transform.range()));
        selector = checker.slice(name);
    }
    let raw = Edit::range_replacement(input.id.to_string(), data.range());
    if index == 1 {
        let model = call.arguments.find_argument_value("estimator", 0)?;
        if !matches!(model, Expr::Call(_) | Expr::Name(_)) {
            return None;
        }
        let (_, import) = resolve_or_import(
            checker,
            ImportTarget::Member {
                module: "sklearn.pipeline",
                member: "make_pipeline",
            },
            call.start(),
        )?;
        edits.extend(import);
        edits.push(Edit::range_replacement(
            format!("make_pipeline({selector}, {})", checker.slice(model)),
            model.range(),
        ));
    } else {
        let Stmt::Assign(assign) = stmt else {
            return None;
        };
        let [Expr::Tuple(out)] = assign.targets.as_slice() else {
            return None;
        };
        let [Expr::Name(train), Expr::Name(test), ..] = out.elts.as_slice() else {
            return None;
        };
        if assign.value.range() != call.range()
            || !checker.semantic().is_available("selector")
            || train.id == "selector"
            || test.id == "selector"
            || checker
                .indexer()
                .in_multi_statement_line(stmt, checker.source())
        {
            return None;
        }
        let indent = own_line_indentation(checker, stmt)?;
        let nl = checker.stylist().line_ending().as_str();
        let (train, test) = (&train.id, &test.id);
        edits.push(Edit::insertion(format!("{nl}{indent}selector = {selector}.fit({train}){nl}{indent}{train} = selector.transform({train}){nl}{indent}{test} = selector.transform({test})"),stmt.end()));
    }
    Some(Fix::unsafe_edits(raw, edits))
}
