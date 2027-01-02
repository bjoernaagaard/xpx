use ruff_python_ast::{BoolOp, CmpOp, Expr, ExprCall, PythonVersion, Stmt, UnaryOp};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::{has_keyword_unpacking, in_raises_context, int_value};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/json-unknown-keyword",
    name: "json-unknown-keyword",
    pack: Pack::Python,
    severity: Severity::Error,
    fix_safety: FixSafety::None,
    summary: "Avoid unknown keyword arguments forwarded to JSONDecoder or JSONEncoder.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall) {
    let Some(qualified) = checker.semantic().resolve_qualified_name(&call.func) else {
        return;
    };
    let ["json", func @ ("loads" | "load" | "dumps" | "dump")] = qualified.segments() else {
        return;
    };
    if !super::imported(checker, &call.func, "json")
        || has_keyword_unpacking(&call.arguments)
        || call.arguments.find_keyword("cls").is_some()
        || in_raises_context(checker)
    {
        return;
    }
    let func = *func;
    let target = checker.target_version();
    let is_decode = matches!(func, "loads" | "load");
    for kw in &call.arguments.keywords {
        let Some(arg) = kw.arg.as_ref() else {
            continue;
        };
        let name = arg.as_str();
        if accepts_keyword(func, name, target)
            || (name == "array_hook" && is_decode && in_py315_guard(checker, call.range()))
        {
            continue;
        }
        checker.report(&RULE, kw.range(), format_message(func, name));
    }
}

fn accepts_keyword(func: &str, name: &str, target: PythonVersion) -> bool {
    match func {
        "loads" | "load" => {
            (func == "loads" && name == "s")
                || (func == "load" && name == "fp")
                || (name == "array_hook" && target >= PythonVersion::PY315)
                || matches!(name, "cls" | "object_hook" | "parse_float" | "parse_int")
                || matches!(name, "parse_constant" | "object_pairs_hook" | "strict")
        }
        "dumps" | "dump" => {
            (func == "dump" && name == "fp")
                || matches!(name, "obj" | "skipkeys" | "ensure_ascii" | "check_circular")
                || matches!(name, "allow_nan" | "cls" | "indent" | "separators")
                || matches!(name, "default" | "sort_keys")
        }
        _ => false,
    }
}

fn format_message(func: &str, kw: &str) -> String {
    match (func, kw) {
        ("load", "s") => "`json.load` has no `s` argument: `json.load` passes `fp.read()` to `json.loads` as `s`, which raises TypeError for multiple values for argument `s`. Remove it.".to_owned(),
        ("loads" | "load", "array_hook") => format!(
            "`json.{func}` has no `array_hook` argument before Python 3.15: without `cls=` it reaches the `JSONDecoder` constructor, which raises TypeError. Remove it or target Python 3.15+."
        ),
        ("loads" | "load", "encoding") => format!(
            "`json.{func}` has no `encoding` argument: without `cls=` it reaches the `JSONDecoder` constructor, which raises TypeError. Remove it, and decode non-UTF-8 bytes explicitly before calling `json.{func}`."
        ),
        ("loads" | "load", _) => format!(
            "`json.{func}` has no `{kw}` argument: without `cls=` it reaches the `JSONDecoder` constructor, which raises TypeError. Remove it."
        ),
        _ => format!(
            "`json.{func}` has no `{kw}` argument: without `cls=` it reaches the `JSONEncoder` constructor, which raises TypeError. Remove it."
        ),
    }
}

fn in_py315_guard(checker: &Checker<'_>, range: TextRange) -> bool {
    let sem = checker.semantic();
    let guarded = |test: &Expr, truth| requires_py315(checker, test, truth);
    sem.current_expressions().any(|expr| match expr {
        Expr::If(branch) if !branch.test.range().contains_range(range) => {
            guarded(&branch.test, branch.body.range().contains_range(range))
        }
        Expr::BoolOp(op) => op
            .values
            .iter()
            .take_while(|v| v.end() <= range.start())
            .any(|v| guarded(v, op.op == BoolOp::And)),
        _ => false,
    }) || sem.current_statements().any(|stmt| {
        let Stmt::If(branch) = stmt else { return false };
        // Reaching a later clause implies every earlier test failed.
        let tests = std::iter::once((&*branch.test, &branch.body)).chain(
            branch
                .elif_else_clauses
                .iter()
                .filter_map(|clause| Some((clause.test.as_ref()?, &clause.body))),
        );
        tests
            .take_while(|(test, _)| test.end() <= range.start())
            .any(|(test, body)| {
                guarded(
                    test,
                    body.last().is_some_and(|last| range.end() <= last.end()),
                )
            })
    })
}

fn requires_py315(checker: &Checker<'_>, test: &Expr, truth: bool) -> bool {
    match test {
        Expr::BoolOp(op) if truth == (op.op == BoolOp::And) => {
            op.values.iter().any(|v| requires_py315(checker, v, truth))
        }
        Expr::UnaryOp(op) if op.op == UnaryOp::Not => requires_py315(checker, &op.operand, !truth),
        Expr::Compare(cmp) => {
            let Some((left, op, right)) = cmp.as_single() else {
                return false;
            };
            let op = if truth { *op } else { op.negate() };
            match op {
                CmpOp::GtE | CmpOp::Gt | CmpOp::Eq => {
                    lower_bound(checker, left, right, op == CmpOp::Gt)
                }
                CmpOp::LtE | CmpOp::Lt => lower_bound(checker, right, left, op == CmpOp::Lt),
                _ => false,
            }
        }
        _ => false,
    }
}

fn lower_bound(checker: &Checker<'_>, version: &Expr, bound: &Expr, strict: bool) -> bool {
    let Expr::Tuple(tuple) = bound else {
        return false;
    };
    let [major, minor, ..] = tuple.elts.as_slice() else {
        return false;
    };
    let (Some(major), Some(minor)) = (int_value(major), int_value(minor)) else {
        return false;
    };
    let (base, pair) = match version {
        Expr::Subscript(sub) => {
            let Expr::Slice(slice) = sub.slice.as_ref() else {
                return false;
            };
            let end = slice.upper.as_deref().and_then(int_value);
            if !matches!(end, Some(2 | 3))
                || slice.step.is_some()
                || slice
                    .lower
                    .as_deref()
                    .is_some_and(|e| int_value(e) != Some(0))
            {
                return false;
            }
            (sub.value.as_ref(), end == Some(2))
        }
        _ => (version, false),
    };
    // Python 3.14.x is greater than (3, 14), but its [:2] is not.
    ((major, minor) >= (3, 15) || (strict && pair && (major, minor) == (3, 14)))
        && checker
            .semantic()
            .matches_qualified_name(base, &["sys", "version_info"])
        && super::imported(checker, base, "sys")
}
