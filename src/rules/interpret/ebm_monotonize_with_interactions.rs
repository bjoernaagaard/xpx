use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::{Arguments, Expr, ExprAttribute, ExprCall, ExprName, Number, Stmt};
use ruff_python_semantic::{BindingKind, ScopeKind};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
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

    let fix =
        set_keyword_edit(checker, &ctor_call.arguments, "interactions", "0").map(Fix::unsafe_edit);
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
        && let Expr::Call(inner) = attr.value.as_ref()
        && is_ebm_ctor(checker, inner)
    {
        return Some(inner);
    }
    None
}

fn is_self_method_call(expr: &Expr, name: &str) -> bool {
    matches!(
        expr,
        Expr::Call(call)
            if matches!(
                call.func.as_ref(),
                Expr::Attribute(attr)
                    if matches!(attr.value.as_ref(), Expr::Name(n) if n.id.as_str() == name)
            )
    )
}

fn resolve_ebm_ctor<'a>(checker: &Checker<'a>, receiver: &'a ExprName) -> Option<&'a ExprCall> {
    let name = receiver.id.as_str();
    let active_scope = checker.semantic().scope_id;
    let binding_id = checker
        .semantic()
        .scopes
        .ancestor_ids(active_scope)
        .find_map(|sid| {
            let scope = &checker.semantic().scopes[sid];
            match scope.kind {
                ScopeKind::Generator { .. } | ScopeKind::Function(_) | ScopeKind::Lambda(_) => {
                    scope.get(name)
                }
                _ => None,
            }
        })
        .or_else(|| checker.semantic().resolve_name(receiver))?;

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
    if call.arguments.keywords.iter().any(|kw| kw.arg.is_none()) {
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

fn set_keyword_edit(
    checker: &Checker<'_>,
    args: &Arguments,
    name: &str,
    value: &str,
) -> Option<Edit> {
    if let Some(kw) = args.find_keyword(name) {
        if checker
            .tokens()
            .in_range(kw.value.range())
            .iter()
            .any(|t| t.kind() == TokenKind::Comment)
        {
            return None;
        }
        return Some(Edit::range_replacement(value.to_string(), kw.value.range()));
    }
    if args.args.iter().any(Expr::is_generator_expr)
        || checker.indexer().comment_ranges().intersects(args.range())
    {
        return None;
    }
    let tokens = checker.tokens().in_range(args.range());
    let rpar = tokens.last()?;
    if rpar.kind() != TokenKind::Rpar {
        return None;
    }
    let kw_text = format!("{name}={value}");
    if args.is_empty() {
        return Some(Edit::insertion(kw_text, rpar.start()));
    }
    let last_non_trivia = tokens[..tokens.len().saturating_sub(1)]
        .iter()
        .rev()
        .find(|t| !t.kind().is_trivia() && t.kind() != TokenKind::Comma)?;
    Some(Edit::insertion(
        format!(", {kw_text}"),
        last_non_trivia.end(),
    ))
}
