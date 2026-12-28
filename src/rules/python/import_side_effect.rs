use ruff_python_ast::{Expr, Stmt, helpers::any_over_body};
use ruff_source_file::LineRanges;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/import-side-effect",
    name: "import-side-effect",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Defer module-level calls and environment access until runtime.",
};

pub fn check(checker: &mut Checker<'_>, expr: &Expr) {
    let sem = checker.semantic();
    if sem.current_statement_parent().is_some() {
        return;
    }
    let stmt = sem.current_statement();
    match expr {
        Expr::Call(call) if matches!(stmt,Stmt::Expr(e) if e.value.range()==call.range()) => {
            if !exempt(checker, &call.func) && importable(checker) {
                let msg="$CALL runs when the module is imported. Move it into a function that main() or the caller runs.".replace("$CALL",checker.slice(call.func.as_ref()));
                checker.report(&RULE, call.range(), msg);
            }
        }
        Expr::Attribute(a)
            if matches!(
                stmt,
                Stmt::Expr(_) | Stmt::Assign(_) | Stmt::AnnAssign(_) | Stmt::AugAssign(_)
            ) && !sem.current_expressions().any(Expr::is_lambda_expr)
                && (matches!(a.value.as_ref(),Expr::Name(n) if n.id=="os" && sem.resolve_name(n).is_none())
                    || sem.matches_qualified_name(&a.value, &["os"])
                        && (checker.resolves_unambiguously_to_module(&a.value, "os")
                            || matches!(a.value.as_ref(),Expr::Name(n) if n.id=="os")))
                && importable(checker) =>
        {
            checker.report(&RULE,a.range(),"This reads or sets the environment when the module is imported. Read it once in main() and pass the value down.");
        }
        _ => {}
    }
}

fn importable(checker: &Checker<'_>) -> bool {
    checker
        .path()
        .file_name()
        .is_none_or(|s| s != "__main__.py")
        && checker
            .module_body()
            .iter()
            .any(|s| matches!(s, Stmt::FunctionDef(_) | Stmt::ClassDef(_)))
        && !checker.indexer().comment_ranges().iter().any(|r| {
            let text = checker
                .slice(*r)
                .strip_prefix('#')
                .unwrap_or_default()
                .trim_start();
            (text.starts_with("%%")
                || text.starts_with("<codecell>")
                || text
                    .strip_prefix("In[")
                    .and_then(|s| s.split_once(']'))
                    .is_some_and(|(n, _)| n.bytes().all(|b| b.is_ascii_digit() || b == b' ')))
                && checker.source().line_start(r.start()) == r.start()
        })
}

fn exempt(checker: &Checker<'_>, func: &Expr) -> bool {
    let name = match func {
        Expr::Attribute(a) => {
            if matches!(
                a.attr.as_str(),
                "append"
                    | "extend"
                    | "update"
                    | "add"
                    | "remove"
                    | "discard"
                    | "insert"
                    | "setdefault"
                    | "pop"
                    | "clear"
                    | "sort"
                    | "include_router"
                    | "add_typer"
                    | "add_middleware"
                    | "mount"
            ) || (a.attr.as_str() == "importorskip"
                && matches!(a.value.as_ref(),Expr::Name(n) if n.id=="pytest"))
            {
                return true;
            }
            a.attr.as_str()
        }
        Expr::Name(n) => n.id.as_str(),
        _ => return false,
    };
    if name.starts_with("register") || name.starts_with("_register") {
        return true;
    }
    let Expr::Name(n) = func else { return false };
    let sem = checker.semantic();
    let Some(Stmt::FunctionDef(f)) = sem
        .resolve_name(n)
        .and_then(|id| sem.binding(id).statement(sem))
    else {
        return false;
    };
    any_over_body(&f.body, |e| match e {
        Expr::Call(c) => matches!(c.func.as_ref(),Expr::Name(n) if n.id=="globals"),
        Expr::Attribute(a) => {
            a.attr.as_str() == "modules" && matches!(a.value.as_ref(),Expr::Name(n) if n.id=="sys")
        }
        _ => false,
    })
}
