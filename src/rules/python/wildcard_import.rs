use std::collections::BTreeSet;

use ruff_diagnostics::{Edit, Fix};
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{Expr, ExprContext, Stmt, StmtImportFrom};
use ruff_python_semantic::ScopeKind;
use ruff_text_size::Ranged;

use crate::checker::Checker;
use crate::registry::{FixSafety, Pack, RuleMeta, Severity};

pub static RULE: RuleMeta = RuleMeta {
    id: "python/wildcard-import",
    name: "wildcard-import",
    pack: Pack::Python,
    severity: Severity::Warning,
    fix_safety: FixSafety::Unsafe,
    summary: "Import explicit names instead of using wildcard star imports.",
};

pub fn check(checker: &mut Checker<'_>, stmt: &StmtImportFrom) {
    let Some(star) = stmt.names.iter().find(|alias| alias.name.as_str() == "*") else {
        return;
    };
    if stmt.level == 0 && stmt.module.as_deref() == Some("numpy") {
        return;
    }
    let module = format_module(stmt);
    let message = format!(
        "Star import from {module} import * hides where names come from and breaks plain-text search. Import the specific names or import {module} directly."
    );
    let fix = explicit_import_fix(checker, stmt, star.range());
    checker.report_full(&RULE, RULE.severity, stmt.range(), message, fix);
}

fn format_module(stmt: &StmtImportFrom) -> String {
    let mut out =
        String::with_capacity(stmt.level as usize + stmt.module.as_deref().map_or(0, str::len));
    for _ in 0..stmt.level {
        out.push('.');
    }
    if let Some(name) = stmt.module.as_deref() {
        out.push_str(name);
    }
    out
}

fn explicit_import_fix(
    checker: &Checker<'_>,
    stmt: &StmtImportFrom,
    star_range: ruff_text_size::TextRange,
) -> Option<Fix> {
    if stmt.names.len() != 1
        || !matches!(checker.semantic().current_scope().kind, ScopeKind::Module)
        || checker.indexer().comment_ranges().intersects(stmt.range())
        || count_star_imports(checker.module_body()) != 1
    {
        return None;
    }

    let names = collect_unresolved_names(checker);
    if names.is_empty() {
        return None;
    }
    let replacement = names.into_iter().collect::<Vec<_>>().join(", ");
    Some(Fix::unsafe_edit(Edit::range_replacement(
        replacement,
        star_range,
    )))
}

fn count_star_imports(body: &[Stmt]) -> usize {
    struct StarCounter(usize);
    impl<'a> Visitor<'a> for StarCounter {
        fn visit_stmt(&mut self, stmt: &'a Stmt) {
            if let Stmt::ImportFrom(import_from) = stmt
                && import_from.names.iter().any(|a| a.name.as_str() == "*")
            {
                self.0 += 1;
            }
            visitor::walk_stmt(self, stmt);
        }
    }
    let mut counter = StarCounter(0);
    counter.visit_body(body);
    counter.0
}

fn collect_unresolved_names<'a>(checker: &Checker<'a>) -> BTreeSet<&'a str> {
    struct UnresolvedCollector<'a, 'b> {
        checker: &'b Checker<'a>,
        names: BTreeSet<&'a str>,
    }

    impl<'a> Visitor<'a> for UnresolvedCollector<'a, '_> {
        fn visit_expr(&mut self, expr: &'a Expr) {
            if let Expr::Name(name) = expr
                && matches!(name.ctx, ExprContext::Load)
            {
                let id = name.id.as_str();
                if self.checker.semantic().resolve_name(name).is_none()
                    && !self.checker.semantic().has_builtin_binding(id)
                    && !(id.starts_with("__") && id.ends_with("__"))
                {
                    self.names.insert(id);
                }
            }
            visitor::walk_expr(self, expr);
        }
    }

    let mut collector = UnresolvedCollector {
        checker,
        names: BTreeSet::new(),
    };
    collector.visit_body(checker.module_body());
    collector.names
}
