use super::{one_arg, range_call, suite, unsafe_replacement};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_python_ast::{
    Expr, ExprCall, Stmt, StmtFor,
    helpers::{any_over_body, any_over_expr},
};
use ruff_python_trivia::indentation_at_offset;
use ruff_text_size::Ranged;
use ruff_text_size::TextRange;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/random-draw-loop",
    name: "random-draw-loop",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Draw random values in batches with size=.",
};

pub fn check(checker: &mut Checker<'_>, f: &StmtFor) {
    if !matches!(&*f.target,Expr::Name(n) if n.id=="_") {
        return;
    }
    let Some(iter) = range_call(checker, f) else {
        return;
    };
    if any_over_body(&f.body, |e| e.as_call_expr().is_some_and(draw)) {
        let fix = batch(checker, f, iter);
        checker.report_full(&RULE,RULE.severity,f.range(),"Draw independent values in one call with size=. This may change the order of the draws.",fix);
    }
}
/// Whether `c` is a generator method that draws a single value.
fn draw(c: &ExprCall) -> bool {
    let Some(a) = c.func.as_attribute_expr() else {
        return false;
    };
    let receiver = match &*a.value {
        Expr::Name(n) => n.id.as_str(),
        Expr::Attribute(v) => v.attr.as_str(),
        _ => return false,
    };
    if !matches!(receiver, "rng" | "generator" | "random_state" | "rs") {
        return false;
    }
    let method = a.attr.as_str();
    let size_position = match method {
        "random" | "standard_normal" => 0,
        "choice" | "exponential" | "poisson" => 1,
        "uniform" | "normal" | "integers" | "lognormal" | "gamma" | "beta" | "binomial" => 2,
        _ => return false,
    };
    let args = &c.arguments;
    // `out=` fills an existing array. Only these two methods accept it.
    if matches!(method, "random" | "standard_normal")
        && args
            .find_argument_value("out", 2)
            .is_some_and(|out| !out.is_none_literal_expr())
    {
        return false;
    }
    match args.find_argument_value("size", size_position) {
        Some(size) => size.is_none_literal_expr(),
        // `*args` and `**kwargs` can carry a size, so such a call is not known to be scalar.
        None => {
            !args.args.iter().any(Expr::is_starred_expr)
                && args.keywords.iter().all(|keyword| keyword.arg.is_some())
        }
    }
}

fn batch(checker: &Checker<'_>, f: &StmtFor, iter: &ExprCall) -> Option<ruff_diagnostics::Fix> {
    let count = one_arg(iter)?;
    if !f.orelse.is_empty()
        || f.is_async
        || !matches!(count, Expr::Name(_) | Expr::NumberLiteral(_))
    {
        return None;
    }
    let stmt = checker.semantic().current_statement();
    let init = suite(checker, stmt, checker.semantic().current_statement_parent())?
        .previous_sibling()?
        .as_assign_stmt()?;
    let [Expr::Name(out)] = init.targets.as_slice() else {
        return None;
    };
    if !init.value.as_list_expr()?.elts.is_empty() {
        return None;
    }
    let (base, append) = match f.body.as_slice() {
        [Stmt::Expr(e)] => (None, e),
        [Stmt::Assign(a), Stmt::Expr(e)] => (Some(a), e),
        _ => return None,
    };
    let call = append.value.as_call_expr()?;
    let func = call.func.as_attribute_expr()?;
    if func.attr.as_str() != "append" || func.value.as_name_expr()?.id != out.id {
        return None;
    }
    let value = one_arg(call)?;
    let mut rhs = value;
    if let Some(a) = base {
        let [Expr::Name(name)] = a.targets.as_slice() else {
            return None;
        };
        rhs = &a.value;
        rhs.as_call_expr()?;
        if !any_over_expr(value, |e| matches!(e,Expr::Name(n) if n.id==name.id)) {
            return None;
        }
    }
    let mut first = rhs;
    while let Expr::BinOp(op) = first {
        first = &op.left;
    }
    let random = first.as_call_expr()?;
    let method = random.func.as_attribute_expr()?;
    let max_args = match method.attr.as_str() {
        "random" | "standard_normal" => 0,
        "uniform" | "normal" | "integers" => 2,
        _ => return None,
    };
    let args = &random.arguments;
    if !draw(random)
        || !args.keywords.is_empty()
        || args.len() > max_args
        || args
            .args
            .iter()
            .any(|e| !matches!(e, Expr::Name(_) | Expr::NumberLiteral(_)))
    {
        return None;
    }
    if matches!(value, Expr::Named(_) | Expr::Yield(_) | Expr::YieldFrom(_))
        || any_over_expr(value, |e| match e {
            Expr::Call(c) => c.range() != random.range(),
            Expr::Name(n) => n.id == out.id || n.id == "_",
            _ => false,
        })
        || checker.slice(value).contains(['\n', '\r'])
    {
        return None;
    }
    let mut params: Vec<_> = args.args.iter().map(|arg| checker.slice(arg)).collect();
    let n = checker.slice(count);
    let size = if value.range() == random.range() {
        format!("size={n}")
    } else {
        format!("size=({n}, 1)")
    };
    params.push(&size);
    let mut text = checker.slice(rhs).to_owned();
    text.replace_range(
        usize::from(args.start() - rhs.start())..usize::from(args.end() - rhs.start()),
        &format!("({})", params.join(", ")),
    );
    let replacement = if let Some(a) = base {
        let indent = indentation_at_offset(init.start(), checker.source())?;
        let nl = checker.stylist().line_ending().as_str();
        format!(
            "{} = {text}{nl}{indent}{} = {}",
            checker.slice(&a.targets[0]),
            out.id,
            checker.slice(value)
        )
    } else {
        format!("{} = {text}", out.id)
    };
    unsafe_replacement(checker, TextRange::new(init.start(), f.end()), replacement)
}
