use crate::checker::Checker;
use crate::edits::last_argument_range;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};
use crate::rules::has_keyword_unpacking;
use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Arguments, Expr, ExprCall};
use ruff_text_size::Ranged;

pub static RULE: RuleMeta = RuleMeta {
    id: "scipy/default-that-warns",
    name: "default-that-warns",
    pack: Pack::Scipy,
    severity: Severity::Warning,
    fix_safety: FixSafety::Mixed,
    summary: "Make SciPy defaults that trigger warnings explicit.",
};

pub fn check(checker: &mut Checker<'_>, call: &ExprCall, path: &[&str]) {
    let args = &call.arguments;
    match path {
        ["sparse", "linalg", "gmres"] => {
            if let Some(callback) = args.find_keyword("callback")
                && !matches!(callback.value, Expr::NoneLiteral(_))
                && args.find_keyword("callback_type").is_none()
                && !has_keyword_unpacking(args)
            {
                checker.report_full(
                    &RULE,
                    RULE.severity,
                    callback.range(),
                    "gmres with callback= and no callback_type= warns DeprecationWarning, \
                    because the default will change. Write callback_type='legacy' to keep \
                    today's calls to the callback, or 'pr_norm' or 'x' for the new ones.",
                    checker.can_insert_quoted_string().then(|| {
                        Fix::safe_edit(Edit::insertion(
                            ", callback_type='legacy'".into(),
                            callback.end(),
                        ))
                    }),
                );
            }
        }
        ["stats", "anderson"]
            if args.find_keyword("method").is_none() && !has_keyword_unpacking(args) =>
        {
            checker.report(
                &RULE,
                call.range(),
                "stats.anderson without method= emits FutureWarning. Pass method='interpolate' \
                or a scipy.stats.MonteCarloMethod instance and read result.pvalue instead of \
                critical_values.",
            );
        }
        ["stats", "anderson_ksamp"]
            if args.find_keyword("variant").is_none()
                && args.find_keyword("midrank").is_none()
                && !has_keyword_unpacking(args)
                && !has_positional(args, 2) =>
        {
            checker.report(
                &RULE,
                call.range(),
                "anderson_ksamp without variant= warns UserWarning. Write variant='midrank', \
                today's default, or variant='right' or 'continuous', and read the result by \
                attribute because it no longer unpacks as a tuple.",
            );
        }
        ["io", reader @ ("hb_read" | "mmread")] => check_reader(checker, args, reader),
        ["ndimage", "zoom"] => check_zoom(checker, args),
        _ => {}
    }
}

// A splat makes the position indeterminate in both positional exclusions.
fn has_positional(args: &Arguments, position: usize) -> bool {
    args.args.len() >= position && !args.args.iter().any(Expr::is_starred_expr)
}

fn check_reader(checker: &mut Checker<'_>, args: &Arguments, reader: &str) {
    if args.find_keyword("spmatrix").is_some() || has_keyword_unpacking(args) {
        return;
    }
    let Some(range) = last_argument_range(checker, args) else {
        return;
    };
    let message = if reader == "hb_read" {
        "hb_read without spmatrix= warns DeprecationWarning, because SciPy 1.20 will return \
        a sparse array. Write spmatrix=True to keep the sparse matrix, or spmatrix=False \
        for a sparse array."
    } else {
        "mmread without spmatrix= warns DeprecationWarning for a sparse file, because SciPy \
        1.20 will return a sparse array. Write spmatrix=True to keep the sparse matrix, or \
        spmatrix=False for a sparse array."
    };
    let fix = Fix::unsafe_edit(Edit::insertion(", spmatrix=True".into(), range.end()));
    checker.report_with_fix(&RULE, range, message, fix);
}

fn check_zoom(checker: &mut Checker<'_>, args: &Arguments) {
    let Some(grid) = args.find_keyword("grid_mode") else {
        return;
    };
    if !matches!(&grid.value, Expr::BooleanLiteral(b) if b.value) || has_positional(args, 5) {
        return;
    }
    if let Some(mode) = args.find_keyword("mode") {
        if !super::plain_string(&mode.value, "constant")
            && !super::plain_string(&mode.value, "wrap")
        {
            return;
        }
    } else if args.args.iter().any(Expr::is_starred_expr) {
        return;
    } else if !has_keyword_unpacking(args) {
        checker.report_with_fix(
            &RULE,
            grid.range(),
            "zoom with grid_mode=True and the default mode 'constant' warns UserWarning, \
            because that mode does not match the grid. Write mode='grid-constant'.",
            Fix::unsafe_edit(Edit::insertion(", mode='grid-constant'".into(), grid.end())),
        );
        return;
    }
    checker.report(
        &RULE,
        grid.range(),
        "zoom with grid_mode=True and mode 'constant' or 'wrap' warns UserWarning, because \
        those modes do not match the grid. Write mode='grid-constant' or mode='grid-wrap'.",
    );
}
