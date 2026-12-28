//! Capture named scopes during the normal Python or notebook check. Both parsers
//! own their ASTs, so only retain names and byte ranges, never a second parse.
use std::cell::Cell;

use ruff_python_ast::statement_visitor::{StatementVisitor, walk_stmt};
use ruff_python_ast::{ModModule, Stmt};
use ruff_python_semantic::{ScopeKind, SemanticModel};
use ruff_text_size::{Ranged, TextRange};

#[derive(Default)]
pub(super) struct Scopes(Vec<(TextRange, String)>);

thread_local! {
    // File checks are synchronous within a Rayon worker. A normal check leaves
    // this slot empty and allocates nothing, including for notebook cells.
    static CAPTURE: Cell<Option<Scopes>> = const { Cell::new(None) };
}

pub(super) fn with_scopes<T>(check: impl FnOnce() -> T) -> (T, Scopes) {
    struct Restore(Option<Scopes>);
    impl Drop for Restore {
        fn drop(&mut self) {
            CAPTURE.set(self.0.take());
        }
    }
    let _restore = Restore(CAPTURE.replace(Some(Scopes::default())));
    let result = check();
    (
        result,
        CAPTURE
            .take()
            .expect("scope capture stays active for one file"),
    )
}

pub(crate) fn capture_scopes(module: &ModModule, semantic: Option<&SemanticModel<'_>>) {
    let Some(mut scopes) = CAPTURE.take() else {
        return;
    };
    if let Some(model) = semantic {
        scopes
            .0
            .extend(model.scopes.iter().filter_map(|scope| match scope.kind {
                ScopeKind::Function(f) => Some((f.range(), f.name.to_string())),
                ScopeKind::Class(c) => Some((c.range(), c.name.to_string())),
                _ => None,
            }));
        scopes.0.sort_unstable_by_key(|(range, _)| range.start());
    } else {
        // Suppression-only checks don't build a semantic model.
        scopes.visit_body(&module.body);
    }
    CAPTURE.set(Some(scopes));
}

impl<'a> StatementVisitor<'a> for Scopes {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::FunctionDef(f) => self.0.push((f.range(), f.name.to_string())),
            Stmt::ClassDef(c) => self.0.push((c.range(), c.name.to_string())),
            _ => {}
        }
        walk_stmt(self, stmt);
    }
}

impl Scopes {
    /// Sweep the ordered scope boundaries once, alongside diagnostics in source order.
    pub(super) fn names(&self) -> impl FnMut(TextRange) -> String + '_ {
        let mut pending = self.0.iter().peekable();
        let mut stack: Vec<(TextRange, &str)> = Vec::new();
        move |range| {
            while let Some((scope, name)) = pending.next_if(|(s, _)| s.start() <= range.start()) {
                while stack
                    .last()
                    .is_some_and(|(s, _)| !s.contains(scope.start()))
                {
                    stack.pop();
                }
                stack.push((*scope, name));
            }
            while stack
                .last()
                .is_some_and(|(s, _)| !s.contains(range.start()))
            {
                stack.pop();
            }
            let mut name = String::new();
            for (_, part) in &stack {
                if !name.is_empty() {
                    name.push('.');
                }
                name.push_str(part);
            }
            name
        }
    }
}
