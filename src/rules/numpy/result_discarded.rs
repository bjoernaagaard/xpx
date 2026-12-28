use super::{numpy_attr, suite};
use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, ExprCall, Stmt, helpers::is_dotted_name};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "numpy/result-discarded",
    name: "result-discarded",
    pack: Pack::Numpy,
    severity: Severity::Error,
    fix_safety: FixSafety::Unsafe,
    summary: "Keep the result of a non-mutating array operation.",
};

pub fn check(checker: &mut Checker<'_>, c: &ExprCall, name: &str) {
    let sem = checker.semantic();
    let stmt = sem.current_statement();
    if !matches!(stmt,Stmt::Expr(e) if e.value.range()==c.range()) {
        return;
    }
    let Some(attr) = c.func.as_attribute_expr() else {
        return;
    };
    let args = &c.arguments;
    if args.find_keyword("out").is_some() || args.find_keyword("copy").is_some() {
        return;
    }
    let input = if numpy_attr(checker, &c.func).is_some() {
        let Some(first) = args.find_positional(0) else {
            return;
        };
        let limit = match name {
            "sort" | "argsort" | "append" | "insert" | "delete" | "reshape" | "ravel"
            | "transpose" | "swapaxes" | "moveaxis" | "squeeze" | "expand_dims" | "flip"
            | "fliplr" | "flipud" | "roll" | "rot90" | "unique" | "pad" | "tile" | "repeat"
            | "resize" | "astype" | "copy" | "asarray" | "ascontiguousarray" | "atleast_1d"
            | "atleast_2d" | "atleast_3d" | "sort_complex" | "trim_zeros" | "where" => usize::MAX,
            "nan_to_num" | "abs" | "absolute" | "sqrt" | "exp" | "log" | "log2" | "log10"
            | "log1p" | "floor" | "ceil" | "trunc" | "rint" | "sign" | "negative" | "square" => 1,
            "round" | "around" => 2,
            "clip" => 3,
            _ => return,
        };
        if args.args.len() > limit {
            return;
        }
        first
    } else {
        if matches!(checker.slice(&*attr.value), "np" | "numpy") {
            return;
        }
        match name {
            "astype" | "reshape" | "ravel" | "flatten" | "swapaxes" | "squeeze" | "cumsum"
            | "cumprod" => {}
            "round" if args.args.len() < 2 => {}
            "clip" if args.args.len() < 3 => {}
            _ => return,
        }
        &*attr.value
    };
    if !matches!(input, Expr::Name(_) | Expr::Attribute(_))
        || side_effect_check(checker, stmt)
        || shown_by_cell(checker, stmt)
    {
        return;
    }
    let fix = (is_dotted_name(input)
        && !super::has_comment(checker, input)
        && !checker.slice(input).contains(['\n', '\r']))
    .then(|| {
        Fix::unsafe_edit(Edit::insertion(
            format!("{} = ", checker.slice(input)),
            stmt.start(),
        ))
    });
    checker.report_full(
        &RULE,
        RULE.severity,
        c.range(),
        format!("{name} returns a new array. Assign the result to keep it."),
        fix,
    );
}

fn side_effect_check(checker: &Checker<'_>, stmt: &Stmt) -> bool {
    for parent in checker.semantic().current_statements().skip(1) {
        match parent {
            Stmt::FunctionDef(f) => {
                return ["time_", "peakmem_", "mem_", "track_"]
                    .iter()
                    .any(|prefix| f.name.starts_with(prefix));
            }
            Stmt::Try(t)
                if t.body
                    .iter()
                    .any(|s| s.range().contains_range(stmt.range())) =>
            {
                return true;
            }
            Stmt::With(w)
                if w.items.iter().any(|item| {
                    let expr = checker.slice(&item.context_expr);
                    [
                        "raises",
                        "warns",
                        "catch_warnings",
                        "deprecated_call",
                        "suppress_warnings",
                        "assert_",
                    ]
                    .iter()
                    .any(|p| expr.contains(p))
                }) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

fn marker(text: &str) -> bool {
    let text = text.trim_start_matches('#').trim_start();
    text.starts_with("%%")
        || text.starts_with("<codecell>")
        || text
            .strip_prefix("In[")
            .and_then(|s| s.split_once(']'))
            .is_some_and(|(n, _)| n.bytes().all(|b| b.is_ascii_digit() || b == b' '))
}

fn shown_by_cell<'a>(checker: &Checker<'a>, stmt: &'a Stmt) -> bool {
    if checker.semantic().current_statement_parent().is_some() {
        return false;
    }
    let next = suite(checker, stmt, None).and_then(|s| s.next_sibling());
    checker.indexer().comment_ranges().iter().any(|comment| {
        (next.is_none()
            || (comment.start() > stmt.end() && next.is_some_and(|n| comment.end() < n.start())))
            && marker(checker.slice(*comment))
    })
}
