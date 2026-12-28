use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{
    Expr, ExprCall, ExprName, ExprSubscript, Stmt, UnaryOp,
    helpers::any_over_expr,
    traversal::{self, EnclosingSuite},
};
use ruff_text_size::{Ranged, TextRange};

use super::{has_comment, numpy_attr, resolves_to};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/axis-reduce-loop",
    name: "axis-reduce-loop",
    pack: Pack::Numpy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Reduce all columns or rows in one NumPy call.",
};
pub fn reduction(name: &str) -> bool {
    matches!(
        name,
        "mean"
            | "nanmean"
            | "median"
            | "nanmedian"
            | "std"
            | "nanstd"
            | "var"
            | "nanvar"
            | "sum"
            | "nansum"
            | "min"
            | "max"
            | "nanmin"
            | "nanmax"
            | "amin"
            | "amax"
            | "ptp"
            | "quantile"
            | "nanquantile"
            | "percentile"
            | "nanpercentile"
            | "average"
            | "count_nonzero"
            | "any"
            | "all"
            | "argmax"
            | "argmin"
            | "nanargmax"
            | "nanargmin"
            | "prod"
            | "nanprod"
    )
}

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, name: &str) {
    let Expr::Attribute(attr) = &*call.func else {
        return;
    };
    let args = &call.arguments;
    let method = attr.value.is_subscript_expr() && reduction(name);
    let row = name == "norm";
    if row {
        if !resolves_to(checker, &attr.value, "numpy")
            || !checker
                .semantic()
                .matches_qualified_name(&attr.value, &["numpy", "linalg"])
            || args.find_keyword("axis").is_some()
        {
            return;
        }
    } else if !method && numpy_attr(checker, &call.func).is_none() {
        return;
    }
    let input = if method {
        &*attr.value
    } else if let Some(first) = args.find_positional(0) {
        first
    } else {
        return;
    };
    let Some(slice) = find_slice(checker, input, row) else {
        return;
    };
    let message = match name {
        "norm" => "Compute all row norms in one call with axis=1.",
        "corrcoef" if args.len() == 2 && input.range() == slice.range => {
            "Compute correlations for all columns with corrcoef(X, y, rowvar=False)[-1, :-1]."
        }
        "corrcoef" => return,
        "sum"
            if args.len() == if method { 1 } else { 2 }
                && args
                    .find_keyword("axis")
                    .is_some_and(|k| checker.slice(&k.value) == "1")
                && input.range() == slice.range =>
        {
            checker.report(
            &RULE, call.range(),
            "Sum all column groups in one matrix product using a column-by-group indicator matrix.",
        );
            return;
        }
        _ if guarded(checker, call) => return,
        _ => "Compute the reduction for all columns in one call with axis=0.",
    };
    let fix = vectorized(checker, call, name, input, &slice)
        .and_then(|text| replace_loop(checker, call, &slice, text));
    checker.report_full(&RULE, RULE.severity, call.range(), message, fix);
}

fn guarded(checker: &Checker<'_>, call: &ExprCall) -> bool {
    let axis = |c: &ExprCall| c.arguments.find_keyword("axis").is_some();
    axis(call)
        || call
            .arguments
            .args
            .iter()
            .any(|arg| any_over_expr(arg, |e| matches!(e,Expr::Call(c) if axis(c))))
        || checker
            .semantic()
            .current_expressions()
            .skip(1)
            .any(|e| match e {
                Expr::Compare(_) | Expr::BoolOp(_) => true,
                Expr::UnaryOp(u) => u.op == UnaryOp::Not,
                Expr::Call(c) => {
                    matches!(&*c.func,Expr::Attribute(a) if reduction(a.attr.as_str()))
                }
                _ => false,
            })
}

struct Slice {
    range: TextRange,
    array: TextRange,
    index: TextRange,
    unparenthesized_named: bool,
}

fn find_slice(checker: &Checker<'_>, input: &Expr, row: bool) -> Option<Slice> {
    let mut found = None;
    any_over_expr(input, |e| {
        let Expr::Subscript(sub) = e else {
            return false;
        };
        let Some(index) = slice_index(sub, row) else {
            return false;
        };
        if !loop_index(checker, index, row) {
            return false;
        }
        let parenthesized = ruff_python_ast::token::parenthesized_range(
            sub.value.as_ref().into(),
            sub.into(),
            checker.tokens(),
        );
        let array = parenthesized.unwrap_or_else(|| sub.value.range());
        found = Some(Slice {
            range: sub.range(),
            array,
            index: index.range(),
            unparenthesized_named: sub.value.is_named_expr() && parenthesized.is_none(),
        });
        true
    });
    found
}

fn slice_index(sub: &ExprSubscript, row: bool) -> Option<&ExprName> {
    if row {
        return sub.slice.as_name_expr();
    }
    let [Expr::Slice(s), Expr::Name(index)] = sub.slice.as_tuple_expr()?.elts.as_slice() else {
        return None;
    };
    (s.lower.is_none() && s.upper.is_none() && s.step.is_none()).then_some(index)
}

fn loop_index(checker: &Checker<'_>, index: &ExprName, row: bool) -> bool {
    let semantic = checker.semantic();
    let Some(id) = semantic.resolve_name(index) else {
        return false;
    };
    let binding = semantic.binding(id);
    if !matches!(binding.kind, ruff_python_semantic::BindingKind::LoopVar) {
        return false;
    }
    if !row
        && semantic.current_expressions().any(|e| {
            let generators: &[ruff_python_ast::Comprehension] = match e {
                Expr::ListComp(c) => &c.generators,
                Expr::DictComp(c) => &c.generators,
                Expr::Generator(c) => &c.generators,
                _ => return false,
            };
            generators
                .iter()
                .any(|g| g.target.range().contains_range(binding.range()))
        })
    {
        return true;
    }
    semantic
        .current_statements()
        .take_while(|stmt| !stmt.is_function_def_stmt())
        .any(|stmt| {
            let Stmt::For(f) = stmt else {
                return false;
            };
            let range =
                matches!(&*f.iter, Expr::Call(c) if semantic.match_builtin_expr(&c.func, "range"));
            f.target.range().contains_range(binding.range())
                && (!row || f.target.is_name_expr() && range)
        })
}

fn vectorized(
    checker: &Checker<'_>,
    call: &ExprCall,
    name: &str,
    input: &Expr,
    slice: &Slice,
) -> Option<String> {
    if slice.unparenthesized_named {
        return None;
    }
    let args = &call.arguments;
    let array = checker.slice(slice.array);
    if !args.keywords.is_empty() || args.args.iter().any(Expr::is_starred_expr) {
        return None;
    }
    if args.is_empty() {
        return Some(format!("{array}.{name}(axis=0)"));
    }
    let func = checker.slice(&*call.func);
    if name == "norm" && args.len() == 1 {
        let before = checker.slice(TextRange::new(input.start(), slice.range.start()));
        let after = checker.slice(TextRange::new(slice.range.end(), input.end()));
        return Some(format!("{func}({before}{array}{after}, axis=1)"));
    }
    if input.range() != slice.range {
        let wrapped = input.as_call_expr()?;
        if name == "mean"
            && args.len() == 1
            && wrapped.arguments.len() == 1
            && wrapped.arguments.find_positional(0)?.range() == slice.range
            && numpy_attr(checker, &wrapped.func)?.attr.as_str() == "abs"
        {
            return Some(format!(
                "{}({array}).mean(axis=0)",
                checker.slice(&*wrapped.func)
            ));
        }
        return None;
    }
    match (name, args.args.as_ref()) {
        ("corrcoef", [_, y]) => Some(format!(
            "{func}({array}, {}, rowvar=False)[-1, :-1]",
            checker.slice(y)
        )),
        ("quantile" | "nanquantile" | "percentile" | "nanpercentile", [_, q]) => {
            Some(format!("{func}({array}, {}, axis=0)", checker.slice(q)))
        }
        (_, [_]) => Some(format!("{func}({array}, axis=0)")),
        _ => None,
    }
}

// Only drop loops whose index starts at zero and is used solely
// to select the slice. Other forms need a choice of output indices.
fn can_vectorize(
    checker: &Checker<'_>,
    target: &Expr,
    iter: &Expr,
    call: &ExprCall,
    slice: &Slice,
) -> bool {
    let Expr::Call(sequence) = iter else {
        return false;
    };
    if sequence.arguments.len() != 1 || sequence.arguments.find_positional(0).is_none() {
        return false;
    }
    let index = checker.slice(slice.index);
    let semantic = checker.semantic();
    let first = match target {
        Expr::Name(n) if semantic.match_builtin_expr(&sequence.func, "range") => n,
        Expr::Tuple(t) if semantic.match_builtin_expr(&sequence.func, "enumerate") => {
            let Some(Expr::Name(n)) = t.elts.first() else {
                return false;
            };
            n
        }
        _ => return false,
    };
    if first.id != index {
        return false;
    }
    let depends_on_target = |expr: &Expr| {
        any_over_expr(expr, |e| {
            let Expr::Name(n) = e else {
                return false;
            };
            if e.range() == slice.index {
                return false;
            }
            semantic
                .resolve_name(n)
                .is_some_and(|id| target.range().contains_range(semantic.binding(id).range()))
        })
    };
    !depends_on_target(&call.func) && !call.arguments.args.iter().any(depends_on_target)
}

fn replace_loop(
    checker: &Checker<'_>,
    call: &ExprCall,
    slice: &Slice,
    text: String,
) -> Option<Fix> {
    let semantic = checker.semantic();
    let mut parents = semantic.current_expressions().skip(1);
    let mut value = call.range();
    let mut parent = parents.next();
    if matches!(&*call.func, Expr::Attribute(a) if a.attr.as_str() == "corrcoef") {
        let Some(Expr::Subscript(s)) = parent else {
            return None;
        };
        let [a, b] = s.slice.as_tuple_expr()?.elts.as_slice() else {
            return None;
        };
        if (checker.slice(a), checker.slice(b)) != ("0", "1") {
            return None;
        }
        value = s.range();
        parent = parents.next();
    }
    if let Some(Expr::ListComp(c)) = parent {
        let [g] = c.generators.as_slice() else {
            return None;
        };
        if !g.ifs.is_empty()
            || g.is_async
            || c.elt.range() != value
            || has_comment(checker, c)
            || !can_vectorize(checker, &g.target, &g.iter, call, slice)
        {
            return None;
        }
        return Some(Fix::unsafe_edit(Edit::range_replacement(text, c.range())));
    }
    let mut stmts = semantic.current_statements();
    let body = stmts.next()?;
    let stmt = stmts.next()?;
    let Stmt::For(f) = stmt else {
        return None;
    };
    if f.body.len() != 1
        || !f.orelse.is_empty()
        || f.is_async
        || !can_vectorize(checker, &f.target, &f.iter, call, slice)
    {
        return None;
    }
    let (range, target) = match body {
        Stmt::Assign(a) if a.value.range() == value => {
            let [Expr::Subscript(out)] = a.targets.as_slice() else {
                return None;
            };
            if !out.value.is_name_expr() || checker.slice(&*out.slice) != checker.slice(slice.index)
            {
                return None;
            }
            (stmt.range(), format!("{}[:]", checker.slice(&*out.value)))
        }
        Stmt::Expr(e) => {
            let append = e.value.as_call_expr()?;
            let method = append.func.as_attribute_expr()?;
            if method.attr.as_str() != "append"
                || append.arguments.len() != 1
                || append.arguments.find_positional(0)?.range() != value
            {
                return None;
            }
            let suite = match stmts.next() {
                Some(p) => traversal::suite(stmt, p),
                None => EnclosingSuite::new(checker.module_body(), stmt.into()),
            }?;
            let Stmt::Assign(init) = suite.previous_sibling()? else {
                return None;
            };
            let [Expr::Name(target)] = init.targets.as_slice() else {
                return None;
            };
            if !init.value.as_list_expr()?.elts.is_empty()
                || method.value.as_name_expr()?.id != target.id
            {
                return None;
            }
            (
                TextRange::new(init.start(), stmt.end()),
                target.id.to_string(),
            )
        }
        _ => return None,
    };
    (!has_comment(checker, range))
        .then(|| Fix::unsafe_edit(Edit::range_replacement(format!("{target} = {text}"), range)))
}
