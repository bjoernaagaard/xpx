use super::{argument_range, grouped_operand, has_comment, numpy_attr, one_arg};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{ArgOrKeyword, Expr, ExprCall, Stmt};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/legacy-polynomial",
    name: "legacy-polynomial",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Use NumPy’s polynomial package with coefficients in ascending order.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    let Some(attr) = numpy_attr(checker, &call.func) else {
        return;
    };
    let np = checker.slice(&*attr.value);
    let hint = match name {
        "polyfit" => "Use Polynomial.fit and convert the result to the original basis.",
        "poly1d" => "Use Polynomial with the coefficients reversed.",
        "polyval" => "Use polynomial.polyval with x first.",
        "roots" => "Use polynomial.polyroots with the coefficients reversed.",
        "poly" => "Use polynomial.polyfromroots.",
        "polyint" | "polyder" => "Use the corresponding numpy.polynomial.polynomial function.",
        _ => "Use arithmetic on Polynomial objects.",
    };
    let fix = migrate(checker, call, name, np);
    checker.report_full(
        &RULE,
        RULE.severity,
        call.range(),
        format!("numpy.{name} is a legacy polynomial API. {hint} The new API uses ascending coefficient order."),
        fix,
    );
}

fn migrate(checker: &Checker<'_>, call: &ExprCall, name: &str, np: &str) -> Option<Fix> {
    let args = &call.arguments;
    if has_comment(checker, call) || args.iter_source_order().any(ArgOrKeyword::is_variadic) {
        return None;
    }
    let coef = |e: &Expr| {
        let range = argument_range(checker, e, args);
        if matches!(e, Expr::List(_) | Expr::Tuple(_)) {
            checker.slice(range).to_owned()
        } else {
            grouped_operand(checker, e, range)
        }
    };
    let text = match name {
        "polyfit"
            if args.len() == 3
                && args.args.len() >= 2
                && let Some(degree) = args.find_argument_value("deg", 2) =>
        {
            let fit = format!(
                "{np}.polynomial.Polynomial.fit{}.convert().coef",
                checker.slice(args)
            );
            if checker.slice(degree) == "1"
                && let Stmt::Assign(a) = checker.semantic().current_statement()
                && a.value.range() == call.range()
                && let [Expr::Tuple(t)] = a.targets.as_slice()
                && let [Expr::Name(slope), Expr::Name(intercept)] = t.elts.as_slice()
                && slope.id != intercept.id
            {
                return Some(Fix::unsafe_edits(
                    Edit::range_replacement(fit, call.range()),
                    [
                        Edit::range_replacement(intercept.id.to_string(), slope.range()),
                        Edit::range_replacement(slope.id.to_string(), intercept.range()),
                    ],
                ));
            }
            format!("{fit}[::-1]")
        }
        "polyval"
            if args.len() == 2
                && let [c, x] = args.args.as_ref() =>
        {
            format!(
                "{np}.polynomial.polynomial.polyval({}, {}[::-1])",
                checker.slice(argument_range(checker, x, args)),
                coef(c)
            )
        }
        "poly" if one_arg(call).is_some() => format!(
            "{np}.polynomial.polynomial.polyfromroots{}[::-1]",
            checker.slice(args)
        ),
        "poly1d" => format!("{np}.polynomial.Polynomial({}[::-1])", coef(one_arg(call)?)),
        "roots" => format!(
            "{np}.polynomial.polynomial.polyroots({}[::-1])",
            coef(one_arg(call)?)
        ),
        "polyder" | "polyint" => format!(
            "{np}.polynomial.polynomial.{name}({}[::-1])[::-1]",
            coef(one_arg(call)?)
        ),
        _ => return None,
    };
    Some(Fix::unsafe_edit(Edit::range_replacement(
        text,
        call.range(),
    )))
}
