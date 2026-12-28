use ruff_python_ast::{Expr, Stmt, helpers::map_callable, token::TokenKind};
use ruff_text_size::{Ranged, TextRange};

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/generic-verb-name",
    name: "generic-verb-name",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::None,
    summary: "Give public functions a name that says what they act on.",
};

const MESSAGE: &str = "$NAME is only a verb, so a search for $NAME also finds every other function with that verb. Add what it acts on, such as load_orders or clean_title.";

pub fn check(checker: &mut Checker<'_>) {
    let body = checker.module_body();
    if body.iter().any(imports_hamilton) {
        return;
    }
    for stmt in body {
        let Stmt::FunctionDef(func) = stmt else {
            continue;
        };
        let name = func.name.as_str();
        if !matches!(
            name,
            "analyze"
                | "apply"
                | "build"
                | "check"
                | "clean"
                | "compute"
                | "convert"
                | "create"
                | "diff"
                | "execute"
                | "fetch"
                | "filter"
                | "format"
                | "get"
                | "handle"
                | "load"
                | "make"
                | "merge"
                | "normalize"
                | "parse"
                | "prepare"
                | "process"
                | "read"
                | "render"
                | "run"
                | "sanitize"
                | "save"
                | "sort"
                | "transform"
                | "update"
                | "validate"
                | "write"
        ) || func
            .decorator_list
            .iter()
            .any(|d| exempt(map_callable(&d.expression)))
        {
            continue;
        }
        let mut range = func.range();
        if let Some(last) = func.decorator_list.last()
            && let Some(token) = checker
                .tokens()
                .in_range(TextRange::new(last.end(), func.name.start()))
                .iter()
                .find(|t| matches!(t.kind(), TokenKind::Def | TokenKind::Async))
        {
            range = TextRange::new(token.start(), func.end());
        }
        let message = MESSAGE.replace("$NAME", name);
        checker.report(&RULE, range, message);
    }
}

fn exempt(expr: &Expr) -> bool {
    let name = match expr {
        Expr::Name(n) => n.id.as_str(),
        Expr::Attribute(a) if a.attr.as_str() == "register" => return true,
        Expr::Attribute(a) => a.attr.as_str(),
        _ => return false,
    };
    matches!(name, "overload" | "fixture" | "singledispatch")
}

fn imports_hamilton(stmt: &Stmt) -> bool {
    let hamilton = |s: &str| s == "hamilton" || s.starts_with("hamilton.");
    match stmt {
        Stmt::Import(i) => i.names.iter().any(|alias| hamilton(alias.name.as_str())),
        Stmt::ImportFrom(i) => i.level == 0 && i.module.as_deref().is_some_and(hamilton),
        _ => false,
    }
}
