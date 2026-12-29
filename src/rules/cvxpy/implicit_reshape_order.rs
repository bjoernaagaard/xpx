use super::leaf;
use crate::checker::Checker;
use crate::diagnostic::Evidence;
use crate::edits::has_continuation_on_range_lines;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::arch::append_keyword;
use crate::rules::pandas::lists_every_argument;
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::ExprCall;
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "cvxpy/implicit-reshape-order",
    name: "implicit-reshape-order",
    pack: Pack::Cvxpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
    summary: "Specify column-major or row-major order for CVXPY reshape, vec and flatten.",
};

pub fn check<'a>(checker: &mut Checker<'a>, call: &'a ExprCall) {
    let args = &call.arguments;
    if !lists_every_argument(args) {
        return;
    }
    let Some((function, required)) = signature(checker, call) else {
        return;
    };
    let (range, edit) = if let Some(order) = args.find_argument_value("order", required.len()) {
        if !order.is_none_literal_expr() {
            return;
        }
        (
            order.range(),
            Edit::range_replacement(r#""F""#.into(), order.range()),
        )
    } else {
        if args.len() != required.len()
            || !required
                .iter()
                .enumerate()
                .all(|(i, name)| args.find_argument_value(name, i).is_some())
            || checker.indexer().comment_ranges().intersects(args.range())
            || has_continuation_on_range_lines(checker, args.range())
        {
            return;
        }
        let Some(edit) = append_keyword(checker, args, r#"order="F""#) else {
            return;
        };
        (call.range(), edit)
    };
    let fix = checker
        .can_insert_quoted_string()
        .then(|| Fix::safe_edit(edit));
    let message = format!(
        "Specify order for CVXPY {function}. Use order=\"F\" for column-major order or order=\"C\" for row-major order."
    );
    checker.report_fact(
        RULE.since("1.6").replacement(&[1, 6]),
        range,
        message,
        fix,
        Evidence::note(
            call.func.range(),
            "CVXPY operation with an implicit element order",
        ),
    );
}

fn signature<'a>(
    checker: &Checker<'a>,
    call: &'a ExprCall,
) -> Option<(&'static str, &'static [&'static str])> {
    if checker.resolves_unambiguously_to_module(&call.func, "cvxpy")
        && !super::ambiguous_class_binding(checker, &call.func)
    {
        let path = checker.semantic().resolve_qualified_name(&call.func)?;
        return match path.segments() {
            ["cvxpy", "reshape"]
            | ["cvxpy", "atoms", "reshape"]
            | ["cvxpy", "atoms", "affine", "reshape"]
            | ["cvxpy", "atoms", "affine", "reshape", "reshape"] => {
                Some(("reshape", &["expr", "shape"]))
            }
            ["cvxpy", "vec"]
            | ["cvxpy", "atoms", "vec"]
            | ["cvxpy", "atoms", "affine", "vec"]
            | ["cvxpy", "atoms", "affine", "vec", "vec"] => Some(("vec", &["X"])),
            _ => None,
        };
    }
    let method = call.func.as_attribute_expr()?;
    match method.attr.as_str() {
        "reshape" if leaf(checker, &method.value).is_some() => Some(("reshape", &["shape"])),
        "flatten" if leaf(checker, &method.value).is_some() => Some(("flatten", &[])),
        _ => None,
    }
}
