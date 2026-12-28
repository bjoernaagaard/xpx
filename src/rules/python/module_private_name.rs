use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::{Expr, Stmt, token::TokenKind};
use ruff_python_parser::{Mode, lexer::lex};
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/module-private-name",
    name: "module-private-name",
    pack: Pack::Python,
    severity: Severity::Info,
    fix_safety: FixSafety::Unsafe,
    summary: "Use public module names and declare exports in __all__.",
};

const MESSAGE: &str = "$NAME is a module level name that starts with an underscore. Give it a public name, and list the names callers may import in __all__.";

pub fn check(checker: &mut Checker<'_>) {
    let body = checker.module_body();
    if body.iter().any(super::imports_hamilton) {
        return;
    }
    let mut candidates = Vec::new();
    for stmt in body {
        let (name, range, decorators) = match stmt {
            Stmt::FunctionDef(f) => (f.name.as_str(), f.name.range(), f.decorator_list.as_slice()),
            Stmt::ClassDef(c) => (c.name.as_str(), c.name.range(), c.decorator_list.as_slice()),
            Stmt::Assign(a) => {
                let Some(Expr::Name(n)) = a.targets.first() else {
                    continue;
                };
                if type_var(&a.value) {
                    continue;
                }
                (n.id.as_str(), n.range(), &[][..])
            }
            Stmt::AnnAssign(a) => {
                let Expr::Name(n) = a.target.as_ref() else {
                    continue;
                };
                if a.value.as_deref().is_some_and(type_var) {
                    continue;
                }
                (n.id.as_str(), n.range(), &[][..])
            }
            _ => continue,
        };
        let Some(public) = name
            .strip_prefix('_')
            .filter(|s| s.starts_with(|c: char| c.is_ascii_alphanumeric()))
        else {
            continue;
        };
        candidates.push((name, range, public, stmt.range(), decorators));
    }
    if candidates.is_empty() {
        return;
    }
    let index = super::TokenRenameIndex::build(checker);
    for (name, range, public, stmt_range, decorators) in candidates {
        let fix = if lex(public, Mode::Expression).next_token() == TokenKind::Identifier {
            super::rename_references_with_index(checker, name, range, public, None, Some(&index))
                .map(|refs| {
                    Fix::unsafe_edits(Edit::range_replacement(public.to_owned(), range), refs)
                })
        } else {
            None
        };
        let span = super::definition_range(checker, stmt_range, decorators, range.start());
        checker.report_full(
            &RULE,
            RULE.severity,
            span,
            MESSAGE.replace("$NAME", name),
            fix,
        );
    }
}

fn type_var(value: &Expr) -> bool {
    matches!(value,Expr::Call(c) if matches!(super::leaf_name(&c.func),Some("TypeVar"|"ParamSpec"|"TypeVarTuple")))
}
