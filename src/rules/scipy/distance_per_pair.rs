use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::Fix;
use ruff_python_ast::helpers::any_over_expr;
use ruff_python_ast::token::parenthesized_range;
use ruff_python_ast::{Comprehension, Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/distance-per-pair",
    name: "distance-per-pair",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Compute distances in one cdist or pdist call.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    if !checker.in_loop() {
        return;
    }
    let Some(name) = checker.semantic().resolve_qualified_name(&call.func) else {
        return;
    };
    let ["scipy", "spatial", "distance", metric] = name.segments() else {
        return;
    };
    if !matches!(
        *metric,
        "braycurtis"
            | "canberra"
            | "chebyshev"
            | "cityblock"
            | "correlation"
            | "cosine"
            | "dice"
            | "euclidean"
            | "hamming"
            | "jaccard"
            | "jensenshannon"
            | "mahalanobis"
            | "minkowski"
            | "rogerstanimoto"
            | "russellrao"
            | "seuclidean"
            | "sokalsneath"
            | "sqeuclidean"
            | "yule"
    ) || !checker.resolves_unambiguously_to_module(&call.func, "scipy")
    {
        return;
    }
    let (span, fix) = array_rewrite(checker, call, metric).unwrap_or((call.range(), None));
    checker.report_full(
        &RULE,
        RULE.severity,
        span,
        format!(
            "This calls {metric} once per pair of points. Stack the points and call \
                 cdist(XA, XB, '{metric}') once, or pdist(X, '{metric}') for pairs within \
                 one array."
        ),
        fix,
    );
}

fn generator<'a>(generators: &'a [Comprehension], arg: &Expr) -> Option<&'a Comprehension> {
    let [item] = generators else {
        return None;
    };
    let (Expr::Name(target), Expr::Name(name)) = (&item.target, arg) else {
        return None;
    };
    (target.id == name.id && item.ifs.is_empty() && !item.is_async).then_some(item)
}

fn array_rewrite(
    checker: &Checker<'_>,
    call: &ExprCall,
    metric: &str,
) -> Option<(ruff_text_size::TextRange, Option<Fix>)> {
    let Expr::Attribute(func) = &*call.func else {
        return None;
    };
    let [a, b] = &*call.arguments.args else {
        return None;
    };
    let mut parents = checker.semantic().current_expressions().skip(1);
    let Expr::ListComp(inner) = parents.next()? else {
        return None;
    };
    let Expr::ListComp(outer) = parents.next()? else {
        return None;
    };
    let Expr::Call(array) = parents.next()? else {
        return None;
    };
    if inner.elt.range() != call.range()
        || outer.elt.range() != inner.range()
        || !call.arguments.keywords.is_empty()
        || array.arguments.len() != 1
        || array.arguments.args.first()?.range() != outer.range()
        || !super::module_member(checker, &array.func, "numpy", "array")
    {
        return None;
    }
    let x = generator(&outer.generators, a)?;
    let y = generator(&inner.generators, b)?;
    if super::has_comment(checker, array)
        || [a, b].iter().any(|arg| {
            any_over_expr(
                &y.iter,
                |e| matches!((e,*arg),(Expr::Name(name),Expr::Name(other)) if name.id==other.id),
            )
        })
        || checker.slice(a) == checker.slice(b)
    {
        return Some((array.range(), None));
    }
    let receiver_range = parenthesized_range((&*func.value).into(), func.into(), checker.tokens())
        .unwrap_or_else(|| func.value.range());
    let replacement = format!(
        "{}.cdist({}, {}, \"{metric}\")",
        checker.slice(receiver_range),
        super::call_arg_slice(checker, &x.iter),
        super::call_arg_slice(checker, &y.iter),
    );
    Some((
        array.range(),
        Some(Fix::unsafe_edit(super::call_edit(
            checker,
            array.range(),
            replacement,
        ))),
    ))
}
