use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, helpers::is_dotted_name};
use ruff_text_size::{Ranged, TextRange};
use std::fmt::Write;

use super::{argument_text, replacement_name};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/legacy-odeint",
    name: "legacy-odeint",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use solve_ivp with time-first callbacks in place of odeint.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, member: &str) {
    if member != "odeint" {
        return;
    }
    let fix = rewrite(checker, call);
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        "Use solve_ivp(fun, (t0, t1), y0, t_eval=t) with time before state. \
         Repeated times raise ValueError and results can differ in the last digits. \
         Keep the default method for large systems to avoid LSODA's dense Jacobian.",
        fix,
    );
}

fn rewrite(checker: &Checker<'_>, call: &ExprCall) -> Option<Fix> {
    let args = &call.arguments;
    let [func, initial, times] = &*args.args else {
        return None;
    };
    if !times.is_name_expr() || !super::rewriteable_call(checker, call) {
        return None;
    }
    let (solver, import) = replacement_name(checker, call, "scipy.integrate", "solve_ivp")?;
    let time_first = match args.find_keyword("tfirst") {
        None => false,
        Some(kw) => kw.value.as_boolean_literal_expr()?.value,
    };
    let callback = if time_first {
        argument_text(checker, call, func).to_owned()
    } else {
        adapter(checker, func, args.find_keyword("args").is_some())?
    };
    let times = checker.slice(times);
    let initial = argument_text(checker, call, initial);
    let mut out =
        format!("{solver}({callback}, ({times}[0], {times}[-1]), {initial}, t_eval={times}");
    for kw in &args.keywords {
        match kw.arg.as_deref()? {
            "tfirst" => {}
            "args" | "rtol" | "atol" => write!(out, ", {}", checker.slice(kw)).ok()?,
            _ => return None,
        }
    }
    out.push_str(").y.T");
    Some(Fix::unsafe_edits(
        Edit::range_replacement(out, call.range()),
        import,
    ))
}

fn adapter(checker: &Checker<'_>, func: &Expr, extra_args: bool) -> Option<String> {
    if let Expr::Lambda(lambda) = func {
        let params = lambda.parameters.as_deref()?;
        let [state, time] = &*params.args else {
            return None;
        };
        if params.len() != 2 || state.default.is_some() || time.default.is_some() || extra_args {
            return None;
        }
        let tail = checker.slice(TextRange::new(time.end(), func.end()));
        return Some(format!("lambda {}, {}{tail}", time.name(), state.name()));
    }
    if !is_dotted_name(func) {
        return None;
    }
    let callback = checker.slice(func);
    let mut root = func;
    while let Expr::Attribute(attr) = root {
        root = &attr.value;
    }
    let root = root.as_name_expr()?.id.as_str();
    let (time, state, extra) = if matches!(root, "t" | "y" | "args") {
        ("time", "state", "params")
    } else {
        ("t", "y", "args")
    };
    let splat = if extra_args {
        format!(", *{extra}")
    } else {
        String::new()
    };
    Some(format!(
        "lambda {time}, {state}{splat}: {callback}({state}, {time}{splat})"
    ))
}
