use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::edits::{ImportTarget, resolve_or_import};
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::{append_keyword, set_keyword};
use crate::rules::linearmodels::has_unpacking;

pub static RULE: RuleMeta = RuleMeta {
    id: "mlforecast/global-target-without-inverse",
    name: "global-target-without-inverse",
    pack: Pack::Mlforecast,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "GlobalSklearnTransformer wrapping FunctionTransformer needs inverse_func.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    if !checker.is_rule_enabled(&RULE) {
        return;
    }

    let Some(Expr::Call(ft_call)) = call.arguments.find_argument_value("transformer", 0) else {
        return;
    };
    if !is_sklearn_function_transformer(checker, &ft_call.func) || has_unpacking(&ft_call.arguments)
    {
        return;
    }

    let Some(func_expr) = ft_call.arguments.find_argument_value("func", 0) else {
        return;
    };
    if matches!(func_expr, Expr::NoneLiteral(_)) {
        return;
    }

    let missing_inverse = match ft_call.arguments.find_argument_value("inverse_func", 1) {
        None => true,
        Some(Expr::NoneLiteral(_)) => true,
        Some(_) => false,
    };
    if !missing_inverse {
        return;
    }

    let message = "GlobalSklearnTransformer wraps a FunctionTransformer with no inverse_func, so MLForecast.predict returns transformed target units without error. Pass inverse_func= to FunctionTransformer or use a reversible scaler.";
    let fix = build_known_inverse_fix(checker, ft_call, func_expr);
    checker.report_fact(
        &RULE,
        call.range(),
        message,
        fix,
        Evidence::note(
            ft_call.range(),
            "A func argument is supplied without an explicit inverse function",
        ),
    );
}

fn is_sklearn_function_transformer(checker: &Checker<'_>, func: &Expr) -> bool {
    if !checker.resolves_unambiguously_to_module(func, "sklearn") {
        return false;
    }
    checker
        .semantic()
        .resolve_qualified_name(func)
        .is_some_and(|q| matches!(q.segments(), ["sklearn", .., "FunctionTransformer"]))
}

fn known_inverse(checker: &Checker<'_>, func_expr: &Expr) -> Option<(&'static str, &'static str)> {
    let module = if checker.resolves_unambiguously_to_module(func_expr, "numpy") {
        "numpy"
    } else if checker.resolves_unambiguously_to_module(func_expr, "math") {
        "math"
    } else {
        return None;
    };
    let qualified = checker.semantic().resolve_qualified_name(func_expr)?;
    let [root, name] = qualified.segments() else {
        return None;
    };
    if *root != module {
        return None;
    }
    let inv = match (module, *name) {
        ("numpy" | "math", "log1p") => "expm1",
        ("numpy" | "math", "expm1") => "log1p",
        ("numpy" | "math", "log") => "exp",
        ("numpy" | "math", "exp") => "log",
        ("numpy", "log2") => "exp2",
        ("numpy", "exp2") => "log2",
        ("numpy", "sqrt") => "square",
        _ => return None,
    };
    Some((module, inv))
}

fn build_known_inverse_fix(
    checker: &Checker<'_>,
    ft_call: &ExprCall,
    func_expr: &Expr,
) -> Option<Fix> {
    let (module, inv_name) = known_inverse(checker, func_expr)?;
    if !matches!(func_expr, Expr::Attribute(_) | Expr::Name(_)) {
        return None;
    }
    let target = ImportTarget::ModuleMember {
        module,
        alias: if module == "numpy" { "np" } else { "math" },
        member: inv_name,
    };
    let (resolved, import_edit) = resolve_or_import(checker, target, ft_call.start())?;
    let inv_expr = resolved.into_owned();

    let arg_edit = if ft_call.arguments.find_keyword("inverse_func").is_some() {
        set_keyword(checker, &ft_call.arguments, "inverse_func", &inv_expr)?
    } else if let Some(pos_inv) = ft_call.arguments.args.get(1) {
        if checker
            .indexer()
            .comment_ranges()
            .intersects(pos_inv.range())
        {
            return None;
        }
        Edit::range_replacement(inv_expr, pos_inv.range())
    } else {
        append_keyword(
            checker,
            &ft_call.arguments,
            &format!("inverse_func={inv_expr}"),
        )?
    };

    Some(Fix::unsafe_edits(arg_edit, import_edit))
}
