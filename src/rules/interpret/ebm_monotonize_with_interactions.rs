use ruff_diagnostics::{Edit, Fix, IsolationLevel};
use ruff_python_ast::{Expr, ExprAttribute, ExprCall, ExprName, Number, Stmt};
use ruff_python_semantic::BindingKind;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::edits::{append_keyword_without_comments, has_comment};
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::has_keyword_unpacking;
use crate::rules::interpret::interpret_member;

pub static RULE: RuleMeta = RuleMeta {
    id: "interpret/ebm-monotonize-with-interactions",
    name: "ebm-monotonize-with-interactions",
    pack: Pack::Interpret,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Warn when calling `monotonize()` on an EBM that still has pairwise interactions enabled.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall, attr: &'a ExprAttribute) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Expr::Name(receiver) = attr.value.as_ref() else {
        return;
    };
    let Some(ctor_call) = resolve_ebm_ctor(checker, receiver) else {
        return;
    };
    if !ctor_has_interactions_enabled(ctor_call) {
        return;
    }

    let args = &ctor_call.arguments;
    let fix = match args.find_keyword("interactions") {
        Some(kw) => (!has_comment(checker, kw.value.range()))
            .then(|| Edit::range_replacement("0".into(), kw.value.range())),
        None => append_keyword_without_comments(checker, args, "interactions=0"),
    }
    .map(|edit| {
        Fix::unsafe_edit(edit).isolate(IsolationLevel::Group(u32::from(ctor_call.start())))
    });
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        format!(
            "Calling {}.monotonize(...) only adjusts univariate shape terms and leaves pairwise EBM interaction terms unmodified (default interactions=\"5x\"), which silently breaks global monotonicity. Set interactions=0 (or exclude pairwise interactions involving the constrained feature) or pass monotone_constraints at fit time.",
            receiver.id
        ),
        fix,
    );
}

fn is_ebm_ctor<'a>(checker: &Checker<'a>, call: &'a ExprCall) -> bool {
    matches!(
        interpret_member(checker, &call.func),
        Some("ExplainableBoostingClassifier" | "ExplainableBoostingRegressor")
    )
}

fn extract_ebm_ctor<'a>(checker: &Checker<'a>, expr: &'a Expr) -> Option<&'a ExprCall> {
    let Expr::Call(call) = expr else {
        return None;
    };
    if is_ebm_ctor(checker, call) {
        return Some(call);
    }
    if let Expr::Attribute(attr) = call.func.as_ref()
        && is_identity_preserving_ebm_method(attr.attr.as_str())
        && let Expr::Call(inner) = attr.value.as_ref()
        && is_ebm_ctor(checker, inner)
    {
        return Some(inner);
    }
    None
}

fn is_identity_preserving_ebm_method(method: &str) -> bool {
    matches!(
        method,
        "fit" | "monotonize" | "set_params" | "sweep" | "remove_terms" | "remove_features"
    )
}

fn is_self_method_call(expr: &Expr, name: &str) -> bool {
    matches!(
        expr,
        Expr::Call(call)
            if matches!(
                call.func.as_ref(),
                Expr::Attribute(attr)
                    if is_identity_preserving_ebm_method(attr.attr.as_str())
                        && matches!(attr.value.as_ref(), Expr::Name(n) if n.id.as_str() == name)
            )
    )
}

fn resolve_ebm_ctor<'a>(checker: &Checker<'a>, receiver: &'a ExprName) -> Option<&'a ExprCall> {
    let name = receiver.id.as_str();
    let binding_id = checker.semantic().resolve_name(receiver)?;

    let owning_scope = checker.semantic().binding(binding_id).scope;
    let mut ctor_found: Option<&'a ExprCall> = None;

    for bid in checker.semantic().scopes[owning_scope].get_all(name) {
        if checker.semantic().rebinding_scopes(bid).is_some() {
            return None;
        }
        let binding = checker.semantic().binding(bid);
        match &binding.kind {
            BindingKind::Annotation => {}
            BindingKind::Assignment => {
                let stmt = binding.statement(checker.semantic())?;
                let rhs = match stmt {
                    Stmt::Assign(assign)
                        if assign.targets.len() == 1
                            && matches!(assign.targets[0], Expr::Name(ref t) if t.id == receiver.id) =>
                    {
                        assign.value.as_ref()
                    }
                    Stmt::AnnAssign(ann) if matches!(ann.target.as_ref(), Expr::Name(t) if t.id == receiver.id) => {
                        ann.value.as_deref()?
                    }
                    _ => return None,
                };
                if let Some(ctor) = extract_ebm_ctor(checker, rhs) {
                    if ctor_found.is_some() {
                        return None;
                    }
                    ctor_found = Some(ctor);
                } else if !is_self_method_call(rhs, name) {
                    return None;
                }
            }
            _ => return None,
        }
    }

    ctor_found
}

fn ctor_has_interactions_enabled(call: &ExprCall) -> bool {
    if has_keyword_unpacking(&call.arguments) {
        return false;
    }
    if call.arguments.find_keyword("exclude").is_some() {
        return false;
    }
    if let Some(inter_kw) = call.arguments.find_keyword("interactions")
        && disables_interactions(&inter_kw.value)
    {
        return false;
    }
    true
}

fn disables_interactions(expr: &Expr) -> bool {
    match expr {
        Expr::NoneLiteral(_) => true,
        Expr::List(list) => list.elts.is_empty(),
        Expr::NumberLiteral(num) => match &num.value {
            Number::Int(int) => int.as_u64() == Some(0),
            Number::Float(val) => *val == 0.0,
            Number::Complex { .. } => false,
        },
        Expr::StringLiteral(lit) => is_zero_multiplier_str(lit.value.to_str()),
        _ => false,
    }
}

fn is_zero_multiplier_str(raw: &str) -> bool {
    let Some(num) = raw.strip_suffix(['x', 'X']) else {
        return false;
    };
    if num == "0" {
        return true;
    }
    let Some(frac) = num.strip_prefix("0.") else {
        return false;
    };
    !frac.is_empty() && frac.bytes().all(|b| b == b'0')
}
